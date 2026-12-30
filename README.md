<h1 align="center">
  <a href="https://bookclerk.app">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/brand/svg/bookclerk-logo-dark.svg">
      <img src="assets/brand/svg/bookclerk-logo.svg" alt="Bookclerk" width="420">
    </picture>
  </a>
</h1>

<p align="center">
  <strong>Your personal book clerk.</strong>
  <br/>
  The freedom to discover, buy, organize&nbsp;and&nbsp;enjoy&nbsp;books
  <br/>
  across formats, stores and devices, starting&nbsp;with&nbsp;audiobooks.
</p>

<div align="center">

[![CI](https://github.com/Bookclerk/bookclerk/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Bookclerk/bookclerk/actions/workflows/ci.yml?query=branch%3Amain)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-3D7F7A.svg)](LICENSE)
[![Status: pre-release](https://img.shields.io/badge/status-pre--release-C84A34.svg)](https://bookclerk.app/download#pre-release)

[Website](https://bookclerk.app) ·
[Docs](https://bookclerk.app/docs) ·
[Get started](https://bookclerk.app/docs/guide/getting-started) ·
[Live demo](https://demo.bookclerk.app) ·
[Privacy](https://bookclerk.app/privacy) ·
[Security](https://bookclerk.app/security)

</div>

> [!WARNING]
> Bookclerk has not had a release yet. The development version changes often
> and may break your library. See
> [what pre-release means](https://bookclerk.app/download#pre-release).

Bookclerk is an independent, open-source app that gives every reader the
freedom to discover, buy, organize and enjoy books across formats, stores and
devices. It brings together your library, your favorite bookstores and the
tools you read and listen with, and it runs on your own computer or server.
It starts with audiobooks.

Stores, players and storage each want to decide how you read. Bookclerk is
built so that you do: buy from any store, keep your books where you like, and
get suggestions you can see the reasons for and correct.

## What you can do today

- **Discover.** Suggestions built from what you finish, rate and wish for, each
  row with its reason. Turn an interest up or down, follow a series, author or
  narrator, and search every store at once.
- **Collect.** Compare prices across stores, keep one wishlist for all of them,
  and see what you already own before you buy. Stores: Libro.fm, Chirp,
  GraphicAudio and LibriVox.
- **Organize.** One library for every store's books and the files you upload,
  with series, authors, narrators, tags, ratings, chapters and covers. Every
  purchase, properly placed.
- **Connect.** Listen in the browser, in phone apps made for Audiobookshelf, or
  through your own [Audiobookshelf](https://www.audiobookshelf.org/) server.
  Save to folders, a NAS, or S3-compatible storage.
- **Control.** Self-hosted, with no Bookclerk account. Plugins add stores,
  storage and services in TypeScript, Python or Rust, each in its own sandbox
  by default, with only the access it declares.

### Planned, not built yet

Bookclerk is for audiobooks today. These are where it is heading, with no
dates:

- eBooks, comics and graphic novels beside the audiobooks
- Following podcasts
- Alerts when a book on your wishlist goes on sale
- Ruling a genre or a kind of content out of your suggestions for good

## Principles

Readers come first, nobody can pay for a place in your suggestions, and you
choose where you buy and which tools you use. The
[Bookclerk principles](https://bookclerk.app/principles) say what we hold
ourselves to.

## Build with Bookclerk

Every store, storage service and integration is a plugin, ours included. Write
one in TypeScript, Python or Rust, test it against the same checks as the
first-party plugins, and license it as you like: the SDKs are MIT OR
Apache-2.0. By default each plugin runs in its own sandbox with only
the access it declares, and one that cannot be confined is not loaded.

Start with [Writing plugins](docs/plugins/README.md) and the
[example plugins](examples), or see
[what you can build](https://bookclerk.app/developers).

## Under the hood

A daemon (`bookclerkd`) serves the web app and the HTTP API, a CLI
(`bookclerk`) does the same work from a terminal, and stores, destinations,
databases and integrations are plugins.

The library GUI and `/api/*` control plane live in Rust (`bookclerkd`) with
operator-token auth. See [docs/server/sign-in.md](docs/server/sign-in.md).

## Architecture at a glance

```mermaid
flowchart LR
  subgraph Storefronts
    Libro["Libro.fm"]
    Chirp
    GA["GraphicAudio"]
    LibriVox
    Podcasts
    ExtSource["external source plugins*"]
  end
  Libro & Chirp & GA & ExtSource --> Scan["scan"]
  LibriVox -- "Add to library" --> DB
  Podcasts -- "Follow a show" --> DB
  Scan --> DB[("library.db")]
  DB --> Acquire["acquire (+ pack)"]
  subgraph Destinations
    Local["local filesystem"]
    S3["S3 / MinIO"]
    ExtOut["output plugins*"]
  end
  Acquire --> Local & S3 & ExtOut
  Services["naming / enrich / search"] --> DB
  Services --> Int["integrations<br/>(Audiobookshelf, SPA Accounts, …)"]
  Services --> Jobs["bookclerkd jobs +<br/>HTTP control plane"]
```

\* Discovered at runtime; see [docs/plugins/README.md](docs/plugins/README.md).

See [docs/internals/architecture.md](docs/internals/architecture.md) for crate layout and data flow.

## Quick start

```bash
cargo build --release -p bookclerk-cli -p bookclerkd \
  -p bookclerk-media-worker -p bookclerk-jail
export PATH="$PWD/target/release:$PATH"

export BOOKCLERK_FILES_DIR=./BookclerkFiles
mkdir -p "$BOOKCLERK_FILES_DIR"
cp config/config.example.toml "$BOOKCLERK_FILES_DIR/config.toml"

# Connect stores in the web UI (Accounts). Sign-ins are sealed into the
# database; passwords are never read from the environment or argv.
bookclerk login   # prints a loopback sign-in URL for a running bookclerkd

bookclerk library scan
bookclerk library acquire --isbn 9780000000000   # or a store's product id
```

First-time setup, auth notes, and “existing files” workflows:
[docs/contributing/build-from-source.md](docs/contributing/build-from-source.md).

## Documentation

| Doc | Topic |
| --- | --- |
| [docs/README.md](docs/README.md) | Documentation index |
| [docs/guide/getting-started.md](docs/guide/getting-started.md) | First start, connecting stores, first books |
| [docs/contributing/build-from-source.md](docs/contributing/build-from-source.md) | Build the binaries and use the CLI |
| [docs/internals/architecture.md](docs/internals/architecture.md) | Components and data flow |
| [docs/server/stores.md](docs/server/stores.md) | Storefront plugins and login |
| [docs/server/output.md](docs/server/output.md) | Local + S3 output, naming |
| [docs/server/integrations.md](docs/server/integrations.md) | Audiobookshelf, SPA Accounts |
| [docs/plugins/README.md](docs/plugins/README.md) | Writing plugins: the model, `plugin.toml`, capabilities and the ABI |
| [docs/server/operations.md](docs/server/operations.md) | Daemon, Docker, systemd |
| [docs/server/configuration.md](docs/server/configuration.md) | `config.toml` and env overrides |
| [docs/guide/from-libation.md](docs/guide/from-libation.md) | Move from classic Libation |
| [docs/server/backups.md](docs/server/backups.md) | Backups, import and export |
| [docs/server/diagnostics.md](docs/server/diagnostics.md) | Opt-in crash/error reports |
| [docs/contributing/research/libation-parity.md](docs/contributing/research/libation-parity.md) | Headless Libation parity matrix |
| [docs/contributing/research/source-candidates.md](docs/contributing/research/source-candidates.md) | Research notes for future stores |

## Example configuration

Minimal multi-store, local + S3 sketch (full example:
[`config/config.example.toml`](config/config.example.toml)):

```toml
[library]
auto_acquire = false
scan_interval_minutes = 60

[output]
format = "enriched_m4b"
naming_profile = "audiobookshelf"
```

`[output]` only seeds the shared `core.output` document the first time a host
enrolls against the database; after that change it with
`bookclerk config set output.<key> <value>` or **Settings → Files and names**.

Storefronts, destinations, and integrations are plugin instances in the
database, not TOML. Each plugin declares its settings in `plugin.toml`
`[[settings]]`; "enabled" is a deployment on a host:

```bash
bookclerk plugins list
bookclerk plugins config set local root /data/Audiobooks
bookclerk plugins config set s3 bucket my-audiobooks
bookclerk plugins config set s3 secret_access_key --secret   # value on stdin
bookclerk plugins deploy s3
bookclerk plugins config set graphicaudio access web          # web | zip | device
bookclerk plugins deploy audiobookshelf
```

The same operations are in **Settings → Plugins**. Store passwords are
entered in Accounts and sealed in the database (see
[docs/server/stores.md](docs/server/stores.md)).

## Binaries

| Binary | Role |
| --- | --- |
| `bookclerk` | One-shot CLI (`auth`, `library`, `integrations`, `plugins`, …) |
| `bookclerkd` | Long-running daemon: scheduled scan/acquire + HTTP API / GUI (optional in-process tray) |
| `bookclerk-media-worker` | Confined child process for one codec job ([docs/server/media.md](docs/server/media.md)) |
| `bookclerk-jail` | Confines a plugin guest, then becomes it ([docs/internals/guest-jail.md](docs/internals/guest-jail.md)) |

The two helpers ship beside the hosts. Without them, a host refuses media work
and declines to load external plugins rather than running either unconfined.

Default listen: `127.0.0.1:8787` and `[::1]:8787`. Public routes: `GET /health`, static UI,
`POST /api/auth/login`. Authenticated: `/api/status`, `/api/jobs`,
`/api/library/*`, plus legacy `/status` `/scan` `/acquire` `/jobs`.
JSON POST bodies need `Content-Type: application/json`.

## Status

Headless multi-source acquire, daemon, destinations, Audiobookshelf
integration, the plugin host, an MVP web library GUI, and an optional
in-process tray→browser companion are in active development. An early desktop
window (Tauri, no listener) can be built from source (see
[docs/contributing/ui/README.md](docs/contributing/ui/README.md#the-desktop-window)). Parity with the Libation Classic/Chardonnay
CLI is tracked in
[docs/contributing/research/libation-parity.md](docs/contributing/research/libation-parity.md):
Bookclerk began as a Rust rewrite of
[Libation](https://github.com/rmcrackan/Libation).

## License

Bookclerk is licensed under the GNU Affero General Public License v3.0 or
later (AGPL-3.0-or-later). Copyright (C) 2026 Bookclerk contributors.

Bookclerk is free software: you can redistribute it and/or modify it under the
terms of the GNU Affero General Public License as published by the Free
Software Foundation, either version 3 of the License, or (at your option) any
later version. It is distributed in the hope that it will be useful, but
WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
FITNESS FOR A PARTICULAR PURPOSE. See the [GNU Affero General Public
License](LICENSE) for more details.

Some parts carry other licenses: the plugin SDKs and examples (so plugin
authors can pick their own license), code ported from other projects, and
vendored third-party code. Each crate's `Cargo.toml`
states its license, and
[docs/contributing/licensing.md](docs/contributing/licensing.md) lists them.

Additional term under section 7(e) of the license: it does not grant rights
under trademark law to use the Bookclerk name or logo. See
[TRADEMARK.md](TRADEMARK.md) for how you may use them.

The media worker links Fraunhofer's FDK AAC library, whose license can't
otherwise be combined with the AGPL, so Bookclerk's own code carries an
exception for it:

> Additional permission under section 7 of the GNU Affero General Public
> License, version 3:
>
> If you modify this program, or any covered work, by linking or combining it
> with the Fraunhofer FDK AAC Codec Library for Android (or a modified version
> of that library), containing parts covered by the terms of the Software
> License for The Fraunhofer FDK AAC Codec Library for Android, the licensors
> of this program grant you additional permission to convey the resulting work.
> Corresponding Source for a non-source form of such a combination shall
> include the source code for the parts of that library used as well as that of
> the covered work.
>
> This permission covers only the code that the Bookclerk contributors license
> under the GNU Affero General Public License, version 3 or later. It does not
> cover code taken from other projects, which stays under its own license, and
> it grants no patent license.

[ADR: FDK AAC and the license exception](docs/adr/fdk-aac-exception.md) says
why.

Contributions are accepted under the [Contributor License Agreement](CLA.md).
