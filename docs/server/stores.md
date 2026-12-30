# Stores reference

This page is the operator's reference for the store plugins: how they
load, their settings, and the commands that drive them. To connect a store
in plain language, see [Stores](../guide/stores.md).

## How stores work

A store is a **storefront plugin**. It can sign in, list accounts, scan a
library and fetch a title (the shared `ContentSource` interface).

- A storefront plugin exports `storefront` under `entrypoints` in its
  manifest. There is no plugin `kind = "source"`. See
  [Plugins](../plugins/README.md).
- You turn a store on for a host by deploying its plugin there:
  `bookclerk plugins deploy <id>`, or **Settings → Plugins**.
- A store's settings are its plugin settings, stored in the plugin
  instance. Nothing about a store lives in `config.toml` or the
  environment.

| Id | Sign-in | Audio | Notes |
| --- | --- | --- | --- |
| `audible` | Amazon OAuth in the browser, served on the library's own address | Adrm or Widevine, decrypted in the plugin | Built on [audible-rs](https://github.com/mkb79/audible-rs) |
| `libro` | Email and password | DRM-free M4B or ZIP | Password entered in Accounts |
| `chirp` | Email and password (GraphQL) | Plain MP3 after URL decryption | Password entered in Accounts |
| `graphicaudio` | Email and password | Plain web, ZIP or device stream | Password entered in Accounts |
| `librivox` | None: every book is free to add | DRM-free MP3, one file a section | Public domain recordings, downloaded from the Internet Archive |
| `podcasts` | None: a show is added by its address | The show's own file, one an episode | Followed shows; see [Podcasts](#podcasts) |

The first-party store plugins live in `crates/bookclerk-plugins/optional/`.
Installed plugins are found on the plugin search path:
`$BOOKCLERK_FILES_DIR/plugins`, or `BOOKCLERK_PLUGIN_DIRS`. Third-party
storefront plugins use the same manifest and instance model.

### Accounts belong to the plugin

A store account belongs to the **plugin key**, not to an instance or a
host. Once an account is connected, every deployed instance of that
plugin, on every host, can scan and acquire for it.

An account id is unique within one plugin. When the same id exists on two
stores, commands that act on one account take `--source`.

## Connecting stores

People connect their own store accounts in **Accounts** in the web app,
signed in as themselves (from an invite link or an integration login).
Operators can't link stores, and there is no `bookclerk auth` command.

Commands for the accounts once they are connected:

| Task | Command |
| --- | --- |
| List accounts | `bookclerk library accounts` |
| Show library status | `bookclerk library status` |
| Leave an account out of scans (its owner can too, on **Accounts**) | `bookclerk library set-scan <account> --scan false [--source <id>]` |
| Turn store sync of a patron's place, ratings and review on or off | `bookclerk library set-personal-sync <account> --sync false [--source <id>]` |
| Disconnect an account (its books stop counting as held; files stay) | `bookclerk library revoke-account <account> [--source <id>]` |
| Scan one store | `bookclerk library scan --source <id> [--instance <plugin-instance-id>]` |
| Acquire one title | `bookclerk library acquire <title-id> [--instance <plugin-instance-id>]` |

### The first scan

Connecting an account, again or for the first time, queues one scan of
that account alone, so its books appear without waiting for the next
scheduled scan.

- It is an ordinary scan job, shown on **Status**. No second one is
  queued while a scan of the same account waits or runs.
- It downloads nothing itself. Books are downloaded afterwards only if
  `library.auto_acquire` is on.
- An account whose scans are turned off is not scanned. That is so for a
  store that links its accounts with scans off, such as a metadata
  provider's [lookup account](../plugins/abi.md#lookup-accounts).

### How a scan reads a library

A scan reads each account's library a page at a time and saves its place
after every page, so a large library never has to arrive in one piece.

- A scan that stops part way, from a restart or a store error, carries on
  from the last saved page the next time, if that was within a day.
- Audible scans after the first ask only for what changed since the last
  one. Every seven days a scan reads the whole library again.
- Libro.fm, Chirp and GraphicAudio have no way to ask for changes, so
  every scan reads the whole library from the store. The plugin remembers
  a fingerprint of each book the last scan saw and passes on only the
  books that are new or changed, and the ones that left. Every seven days
  a scan passes on the whole library again.
- That memory is the plugin's own `SCAN_STATE` database, which the
  plugin's consent lists with its other permissions. Until you approve it,
  these stores pass on the whole library on every scan, as before.
- Each page is saved in a few database writes sized to what your database
  accepts, so the same scan fits the smallest limits an adapter may have. Books the
  library already has, as the store still describes them, are checked
  together for the whole page instead of one at a time.
- A book that leaves an account (a returned loan, a refund) stops counting
  as held by that account: the next scan reports it. Its downloaded files
  stay.
- A scan that runs on a [host](branches.md) works the same way: the
  library hands it the account's place, so an Audible scan on a host also
  asks only for what changed. Libro.fm, Chirp and GraphicAudio scans on a
  host pass on the whole library, since their memory stays on the
  library's own server.

### Store sync

A store that declares personal state (see
[Personal state](../plugins/abi.md#personal-state)) keeps a patron's
listening position, finished marks, ratings, review, reading status and
reading dates in step with their store account. The design is in the
[store state ADR](../adr/store-personal-state.md).

- It runs only for an account linked to exactly one patron, and only
  while the account's switch is on (the default). The patron changes it
  on **Accounts**; an operator uses `library set-personal-sync`.
- The first time, the account's want-to-read list is read before the
  first scan, so its books are wishes while a large library is still
  coming in. After that scan the rest follows, 50 books at a time, and each
  part is kept as soon as it is read.
- It runs after every scan of the account, and for one book after the
  patron edits it or listens: 60 seconds after the first edit or listening
  report that has not synced yet (later ones join that sync rather than
  push it back), 5 seconds after the player closes, and before a book
  starts playing. Opening a book waits up to 3 seconds for the store, so
  playback starts where the store says the patron stopped; a slower store
  finishes in the background and the book opens at Bookclerk's place.
  That late run no longer pulls the store's position (the session's own
  reports would overwrite it); it merges again on the next run.
- What a patron changes is sent by a [job](../internals/jobs.md#job-kinds),
  so it survives a restart and runs on whichever server runs the store's
  plugin. A failed run is tried again a few times over about three
  minutes, and the next scan carries what is still unsent. A store that
  asks to be left alone is asked again after the time it names, for up to
  six hours. Only the syncs while a book plays are kept in memory, and the
  one at the end of the session covers them.
- One account syncs one run at a time. A run stops without writing on
  either side when the account's switch is turned off, or its patron
  changes, while the store is read, and a review is sent only if the
  patron still lets it post, unchanged, just before it goes.
- It runs on a server where the store's plugin is deployed. Elsewhere the
  next scan carries the change.
- Each field merges against the value both sides last agreed on: a side
  that changed wins, and when both changed the newer change wins. Two
  editions of one book on the account settle on the newest value either
  holds. A position syncs, either way, only when the store's runtime of
  the recording matches the library's within 1%. A book the store answers
  for without a position gets Bookclerk's, once a player has reported the
  copy's runtime and it matches the one the store's catalog lists (within
  1%, or a minute), unless what that copy trimmed is unknown (see below). A store that reports no position or review never
  clears one kept in Bookclerk. A position of zero with a change time is
  a restart: from the store it moves the patron to the start, and a
  patron's **Start over** here is sent to the store the same way. A
  pulled position short of the end reopens an edition the patron had
  finished here, so the next play starts there instead of at the start.
- A copy downloaded with part of the store's recording trimmed (Audible's
  brand intro and outro, with `output.strip_audible_brand_audio`) keeps
  its place on the store's timeline: the intro's length is added to a
  position sent to the store and taken off one pulled from it, a store
  position inside the trimmed intro is the start, one inside the trimmed
  outro is the end, and the copy's end is sent as the store's end. The
  trim is recorded with each destination's copy, so destinations may hold
  differently trimmed audio: a position syncs by the copy it was
  listened to on, and moves when you play another one or the book is
  downloaded again with other trimming. A book downloaded before this was
  recorded syncs with no shift until it is downloaded from the store
  again, and so does a copy taken from another library.
- A store read that has not ended after 20 pages fails the run rather
  than merge part of the store's state, and keeps the old sync token so
  the next run reads the same changes again. A change the store failed to
  save is sent again on the next run, and **Accounts** shows it as the
  last error until a run saves everything. A change the store refuses
  stays in Bookclerk and is not sent again until the patron changes it.
  When the store asks to slow down part-way, the run waits as asked and
  sends only what was not saved yet.
- A review goes to the store only when the patron ticks **Also post on**
  for it. Its text may hold line breaks and tabs but no other control
  character, and its headline none, so a store can hand it back as
  written.
- Ratings are kept in half stars and converted to the store's scale on
  the way out: half up to whole stars (3.5 becomes 4), in proportion to
  points, and to a thumb up from 4 stars and down from 2 (in between is
  neutral on a three-way thumb and no rating on a two-way one). What the
  store got is what both sides agree on, so the rounded value coming back
  never replaces the patron's own rating. The other way round, a rating
  read from the store that half stars can't hold exactly (74 points is
  3.5 stars) is not sent back rounded until the patron changes it.
  Narration and story ratings sync only with a store that rates them
  apart, such as Audible; with any other store they stay in Bookclerk.
- A store that holds no books for the account, such as
  [Hardcover](integrations.md#hardcover-shelves), syncs the patron's own
  books in the library, found on the store by their identifiers.
- **Accounts** shows when the account last pulled and pushed, and the last
  error. When another server keeps the account's sign-in and it has
  expired, that server is asked to refresh it: the account shows an error,
  and a book's sync is tried again after 2, 5 and 20 minutes. A sync of
  the whole account waits for the next scan.

#### Want-to-read books on the wishlist

A store that keeps a want-to-read list, such as Audible (its wishlist) or
[Hardcover](integrations.md#hardcover-shelves), is kept in step with the
patron's wishlist, both ways. There is nothing to set up.

- The first sync joins the two lists and removes nothing. A book on the
  store's list that the library does not have becomes a wish, and a wish
  goes on the store's list.
- After that, adding or removing a book on either side does the same on the
  other. When both changed, the later change wins. The store does not say
  when a book was taken off its list, so that counts as done when the sync
  finds it.
- A wish you make or remove reaches the store about a minute later. Changes
  on the store arrive when the whole account syncs, after its scan.
- A book you move to another shelf on the store, such as *Read*, is no
  longer wanted, so its wish goes. A book already on another shelf stays
  there when you wish for it.
- A book the library gets stays on the store's list, also when you remove
  its wish.
- Books coming in are matched by their identifiers (ISBN, ASIN and the
  store's own book id), of any edition. A book no identifier places is
  matched by title and authors, as a wish made by hand is.
- Wishes going out are matched by identifiers only. A wish without one, or
  one the store does not know, stays in Bookclerk alone.
- Turning the account's sync off on **Accounts** stops it. Both lists stay
  as they are.

### Matching to Audible's catalog

Books from other stores, and [uploaded](uploads.md) ones, can get an
Audible ASIN from Audible's public catalog search. This needs no Audible
account, and no store account at all, but it does need a
[metadata provider](integrations.md#open-library-audnexus-and-hardcover)
that knows ASINs, such as `audnexus`.

The match runs after each scan, after each upload or drop folder import
(for its books), and once a day. It also runs about ten minutes after
Bookclerk starts or a metadata provider is deployed. A book that
found no match is searched again after a week, or once another provider is
deployed or the confidence is changed.

The match is made per edition: every held edition that has no ASIN yet
is searched in the marketplace of the store that sells it. A confident
match records the ASIN on the edition, fills in the description, genres,
cover and language the book still lacks, and marks the edition so the
match is not repeated. An ASIN another edition in the library already
has stays with that edition, and the marked edition is not matched again.
An edition that already has an ASIN, such as one an Audible scan
reported with its ASIN, is skipped.

Genres from Audible's catalog are its genre categories (such as *Science
Fiction & Fantasy*, *Fantasy*, *Epic*). The subject keywords the catalog
also sends are never used: they mix a few subjects with Audible's internal
labels, such as `AI_edition_inclusion`.

- It is on while `library.enrich_from_audible = true` (the default).
- `library.enrich_min_confidence` sets how sure a match must be (default
  `90`).
- A title that is itself an ASIN (`B0` and eight letters or digits, or an
  ISBN-10: nine digits and a digit or `X`) is looked up directly. Any other title, including a
  ten-letter one such as *Foundation*, is matched by search and scored.

## Audible

Connect Audible from **Accounts**, which signs in with Amazon OAuth.
Amazon's sign-in opens in a new tab at an address under the library's own
(`/api/portal/sign-in/...`), so it works however you reach the library: a
domain name, a local address, a branch, or the hosted demo. It needs no
extra port and no `public_origin`. Only the browser you started it in can
open it, so sending the address to someone else does nothing. Finish within
ten minutes; after that,
start again from **Accounts**. A clerk's **Accounts** page starts the same
sign-in on its library (see [Connecting stores from a
clerk](sign-in.md#connecting-stores-from-a-clerk)).

The first page is Bookclerk's own. It names the plugin that runs the
sign-in, and **Continue** leads on. The next one is a form for the Audible
store you buy from, preselected from your browser's language, and your
Amazon email and password.

- Your password manager can fill the form. It knows the login by Amazon's
  address and this page is on your library's, so search the manager for
  *Amazon* and choose to fill from there. If your browser fills in your
  Bookclerk password instead, Bookclerk stops it there and says so; it
  never reaches the plugin or Amazon.
- If you use the same password for Bookclerk and Amazon, sign in on
  Amazon's page instead.
- When Amazon refuses the email or the password, the form comes back with
  Amazon's own message.
- When Amazon asks for more, such as a one-time code, a puzzle or an
  approval on your phone, its own page follows in the same tab.
- **Sign in on Amazon's page instead** skips the form, for example to sign
  in another way. Password managers can't fill that page here, because it
  runs in a sandbox that keeps it away from your library.

The password passes through to Amazon and is not stored. The
connected account is named after the account holder, as Amazon gives it.

Sign-in always registers the device as Android: Widevine L3 provisioning
needs an Android registration, so there is no option to register as an
iPhone. Connect again to refresh the sign-in, or when L3 provisioning
needs the device registered again.

The plugin's network grants cover the Amazon and Audible hosts of every
Audible marketplace (`*.amazon.co.uk`, `*.audible.de`, `*.amazon.co.jp`
and so on), so accounts outside the US can refresh their sign-in and sign
the device out when the account is removed. They also cover CloudFront
(`*.cloudfront.net`), where Audible serves the audio files a download
fetches.

> [!NOTE]
> Earlier versions granted only the US hosts, and no CloudFront hosts. After an upgrade the plugin
> keeps running under its earlier grant until you approve the new hosts:
> `bookclerk plugins approve audible --yes` (see
> [Plugins](plugins.md#consent-rides-on-the-version)).

### Decryption and formats

The Audible plugin decrypts Audible's DRM itself. The host's media
packaging (`bookclerk-media`) only remuxes, fixes metadata and encodes
MP3 or Opus.

| Path | When it is used |
| --- | --- |
| **Adrm aaxc** | The default, while `output.widevine = false` |
| **Widevine DASH fMP4/CENC** | With `output.widevine = true`, or automatically after Audible error `000307` |
| **MP3** | With `output.format = "single_mp3"` (Symphonia and LAME) |
| **Opus** | With `output.format = "opus"` (Symphonia and kodecs-opus) |
| **xHE-AAC** | With `output.xhe_aac = true`, on the Widevine path |

Widevine **L3** (software) covers stereo and xHE-AAC. Spatial audio and
Atmos need **L1**, which isn't available on a desktop, as in classic
Libation, so the plugin never asks Audible for them: every license
request is for the stereo edition.

### Quality offers

Audible tells the [daily upgrade check](output.md#upgrading-to-better-files)
which file an account would download for a book today. The plugin asks
Audible's content metadata for each book with the same DRM path, quality
and xHE-AAC choice a download would use, and reads the codec and the
`<FORMAT>_<kHz>_<kbps>` content format from the answer (`AAX_44_128` is
AAC-LC at 44.1 kHz and 128 kbps). Nothing is licensed or downloaded.

Spatial streams (Dolby E-AC-3 and AC-4) are never offered, since the
plugin never downloads them, and an xHE-AAC stream is offered only while
`output.xhe_aac` is on. A book Audible gives no usable answer for is
skipped.

### The Widevine CDM

A Widevine download needs an L3 device file (`.wvd`). The Audible plugin
can get one from AudibleCdm, the service classic Libation uses, but only
after the account's owner allows it:

1. The first download that needs the file fails, and nothing is sent to the
   service.
2. The account's card on the **Accounts** page then asks its owner whether
   to get the file. Only the person the account is linked to can answer.
3. Once they choose **Allow**, download the book again. The plugin gets the
   file, and the library seals it with the account's sign-in in the
   `encrypted_secrets` table. Later downloads use that copy.

The owner can change the answer there at any time. After a refusal, a file
the account already has stays in use. Signing in again registers a new
Android device and gets a new file under the same answer. Revoking the
account forgets the answer.

> [!NOTE]
> AudibleCdm is an unofficial service that Audible doesn't run. To prove the
> account is real, the plugin sends it one signed request for the account's
> information, which the service passes on to Audible. The request carries
> the device token that names this sign-in, and the service can read
> Audible's answer. It never gets your password, your access or refresh
> token, or the signing key, so it can't make other requests as you.

- To never ask the service or the owners, set
  `output.widevine_cdm_provider = "off"`. A file already kept with an account
  stays in use. An account without one can't use the Widevine path.
- To ask another service of the same kind, set
  `output.widevine_cdm_provider` to its URL. The Audible plugin must be
  allowed to reach its host. An owner's answer covers one service, so each
  owner is asked again, and the question names the new host.
- To use a device file of your own, save it as the Audible plugin's
  `widevine_device` setting (see below).

#### Your own device file

The Audible plugin can't read files on the host, so the file is stored as
one of its settings. Bookclerk seals it like a password and never shows it
again.

1. Save the file in base64, on one line:

   ```bash
   openssl base64 -A -in device.wvd | \
     bookclerk plugins config set audible widevine_device --secret
   ```

   Or paste the base64 text into **Settings → Plugins → Audible → Your own
   Widevine device file**.
2. Download the book again.
3. Delete the original file if you don't need it elsewhere. It holds a
   private key.

The text can be up to 16 KiB, which holds a file of about 12 KB. While the
setting is there, every Audible account uses that file, and neither the
service nor the owners are asked. A file that doesn't work fails the
download instead of falling back. To go back, run
`bookclerk plugins config unset audible widevine_device`.

> [!NOTE]
> A [branch](branches.md) gets the file only when the library trusts it with
> every job's secrets. Any other branch follows the rules above for
> accounts without your own file.

A download that a [branch](branches.md) runs for the library follows the
answer given in the library.

When a [branch keeps](branches.md#one-refresh-keeper) an account's
sign-in, a download that the library runs itself has nowhere to keep a new
file. The plugin then remembers the file only while it runs.

### Other Audible options

- **Trim the Audible brand audio**: `output.strip_audible_brand_audio = true`.
  The intro and outro are cut from every Audible download, decrypted or
  already clear, and the chapters move with the audio, so each chapter
  still starts where its narration does. A file that is not MP4 is
  stored untrimmed.
- **Bitrate**, a plugin setting:

  | Setting | Default | Values |
  | --- | --- | --- |
  | `bitrate` | `high` | `high`, `normal` |

  ```sh
  bookclerk plugins config set audible bitrate normal
  ```

Widevine, xHE-AAC and the packaging format are shared `core.output`
settings, seeded once from `[output]`:

```sh
bookclerk config set output.widevine true
bookclerk config set output.xhe_aac false
bookclerk config set output.format enriched_m4b
```

See [Configuration](configuration.md#output-shared).

### Audible credentials

Credentials are stored in `encrypted_secrets` in the database.

> [!NOTE]
> Importing from Libation (`import libation`) brings over account details
> from `AccountsSettings.json` only. IdentityTokens are not converted, so
> connect Audible again in **Accounts**. See
> [Backups, updates, import and export](backups.md).

Low-level sign-in and download notes:
[`crates/bookclerk-plugins/optional/source-audible/README.md`](../../crates/bookclerk-plugins/optional/source-audible/README.md).

## Libro.fm

Connect Libro.fm from **Accounts** with your email and password. Then:

```sh
bookclerk library scan --source libro
bookclerk library acquire --isbn 978…
```

| Setting | Default | Values |
| --- | --- | --- |
| `container` | `m4b` | `m4b`, `zip` |
| `base_url` | the store's | Overrides the API address for sign-in, scans, downloads and the catalog, for testing |

Credentials are stored in `encrypted_secrets` in the database.

Catalog search, title details, related titles and purchase links work
without an account. They use the signed-out catalog of the Libro.fm Android
app's API, with a user agent that names Bookclerk and the app-version header
that API requires. Libro.fm's website pages refuse automated requests, so
the plugin does not read them.

Search lists the title, ISBN, authors, narrators and cover. Title details
add the description, genres, running time, publisher, series, abridged
status, language, list price in US dollars and related titles.

A purchase link points at the matching ISBN on Libro.fm, or else at the
best title-and-author match. A book that the details call reports as not
for sale never gets a link, even through the title match.

The plugin runs as a workerd guest that reaches only `libro.fm` and its
subdomains. Downloads stream to the host, which resumes an interrupted
file where it stopped. With `container = "zip"`, or when Libro.fm offers
no M4B, the title arrives as the store's MP3 ZIP parts; the host expands
them in the confined media worker and keeps their audio files in order.

## Chirp

Connect Chirp from **Accounts** with your email and password. Then:

```sh
bookclerk library scan --source chirp
```

| Setting | Default | Notes |
| --- | --- | --- |
| `graphql_url` | the store's | Overrides the GraphQL address for sign-in, scans, downloads and the catalog, for testing |

The plugin signs in with Chirp's GraphQL `signIn` mutation, not a browser
cookie session. It runs as a workerd guest that reaches only
`*.chirpbooks.com`; cover or audio links Chirp hands out on another host
need that host added to the plugin's network grant. Downloads stream to
the host, which resumes an interrupted track where it stopped.

> [!TIP]
> Some networks get Cloudflare challenges from Chirp. If probes fail, try
> from a normal browser User-Agent context.

Background research:
[Store candidates](../contributing/research/source-candidates.md).

## GraphicAudio

Connect GraphicAudio from **Accounts** with your email and password. Then
pick one of three ways to get the audio with the `access` setting:

| `access` | How it gets audio | Cost |
| --- | --- | --- |
| `web` (default) | The Magento browser player, with CloudFront cookies | No device slot |
| `zip` | Magento's **My Downloadable Products** ZIP | Uses up download attempts |
| `device` | The Access App API's Hi and Lo streams | Uses a device slot (`client_id`) |

```sh
bookclerk plugins config set graphicaudio access web
bookclerk plugins config set graphicaudio bitrate hi
bookclerk plugins config set graphicaudio container auto
bookclerk library scan --source graphicaudio
```

- `bitrate` is `hi` or `lo`, for `device` access.
- `container` is `auto`, `m4b`, `mp3` or `flac`, for `zip` access.
- `import_samples` (default `false`) also lists the free samples the
  Access App offers as library titles, for `device` access.
- `base_url` and `store_url` override the Access App and Magento
  addresses, for testing. Catalog search, details, related titles and
  prices use `store_url` too.

The Magento paths (`web` and `zip`) sign in again for each job with the
password stored, sealed, when the account was connected. An account
connected before GraphicAudio moved to a workerd guest has no stored
password: its scans read the Access App library, and `web` or `zip`
downloads fail until you reconnect it from **Accounts**.

The plugin runs as a workerd guest that reaches only `www.graphicaudio.net`,
`media.graphicaudio.net` and CloudFront. Downloads stream to the host,
which resumes an interrupted file where it stopped. With `zip` access the
title arrives as the store's ZIP; the host expands it in the confined
media worker and keeps its audio files in order. It also asks to link
`graphicaudiosamples.s3.amazonaws.com`, where the store keeps the samples on
its product pages; without that approval its titles have no sample.

Catalog search and Discover read GraphicAudio's public store, which needs no
account. Search and series pages only list a title, a link and a cover. The
plugin's title-details call reads the product page instead: catalog search
uses it to fill the GraphicAudio rows on a results page, and book pages
use it for a title GraphicAudio listed. A product page gives the author,
the cast (shown as narrators), the synopsis, the ISBN, the release date,
the running time, the genre, the review score and the price.

The store's search answers a query it can't match, such as one with a
colon or an author's name, with an alphabetical list of its whole catalog.
The plugin sends the query as plain words, and when the answer still looks
like that list it tries again without the last word, up to three searches,
judging each answer by the words it sent. It stops early when only common
or short words would be left.
If every search gets the list, the plugin returns no results rather than
the list. A later page of results uses the search that worked on page 1,
and comes back empty when that page is the list. Author and narrator
searches are sent once and kept as they come.

> [!NOTE]
> A ZIP purchase also unlocks the app and the browser player. An
> app-only purchase does **not** include a computer ZIP. To test every
> path, buy an M4B, MP3 or FLAC ZIP edition.

Full Magento and device notes:
[Store candidates](../contributing/research/source-candidates.md).

## LibriVox

The `librivox` plugin adds [LibriVox](https://librivox.org), whose
volunteers record books that are in the public domain. It has no accounts:
a patron finds a book in Discover or search and chooses **Add to
library** on its page.

```bash
bookclerk plugins deploy librivox
bookclerk plugins config set librivox quality 64
```

| Key | Default | Meaning |
| --- | --- | --- |
| `quality` | `128` | Which MP3 files to download: `128` (128 kbps) or `64` (64 kbps, about half the size). A recording that has only one of them is downloaded as it is |

- **What a patron needs.** The **Link store accounts** control
  (`link_accounts`), since either way they bring in books. A patron's scope
  applies: a book it hides can't be added.
- **How it is kept.** Each patron's free books are held through an account
  Bookclerk makes at the store the first time (`librivox-…`). It has no
  sign-in, is never scanned and is not shown on **Accounts**.
  `bookclerk library accounts` lists it, and `library revoke-account` takes
  the patron's hold on those books away. Books the operator adds are held
  through `librivox-library`.
- **Where it reads.** Titles come from LibriVox's public API and audio from
  the Internet Archive, so approve `librivox.org`, `archive.org` and
  `*.archive.org` when you turn the plugin on. It asks LibriVox one request at a time, with
  a pause between them, as LibriVox asks of programs.
- **Chapters.** Each section is a chapter with its own title and readers.
- **Copyright.** LibriVox checks that a text is in the public domain in the
  United States only. Where the law differs, check your own country's
  before you add a book.

## Podcasts

The `podcasts` plugin follows podcasts by the address of their feed. It has no
accounts and no catalog to search.

```bash
bookclerk plugins deploy podcasts
```

- **Network.** Anyone can publish a podcast from any site, and its audio is
  often on another one, so the plugin asks for every address (`*`). Approve
  that when you turn it on. The library's own network stays out of reach, as
  for every plugin.
- **Adding a show.** `POST /api/shows` with `{"address": "https://…"}`
  follows a show for the caller. The address is the feed's, or that of a web
  page that names its feed. The web app's page for this comes with the show
  pages.
- **What a patron needs.** The **Link store accounts** control
  (`link_accounts`), since either way they bring titles in. A patron's scope
  applies: a show it hides can't be added.
- **What is downloaded.** The newest three episodes when somebody starts to
  follow a show, then each new one. A person who sets `downloads` to `none`
  gets no downloads. `library.download_episodes = false` turns episode
  downloads off for the whole library.
- **When shows are read.** Each show has its own next check, from how often it
  publishes and what its site asks for: between 15 minutes and 31 days. One
  `show_refresh` job a store reads the ones that are due
  ([how jobs run](../internals/jobs.md)). A show nobody follows is not read.
- **Addresses are secret.** A member's feed has a key in its address, so every
  address is sealed in the database like a password. Only the name of the site
  is shown. A feed that looks like one member's own can't be added yet.
- **How it is kept.** Shows and episodes belong to the library, through an
  account named `podcasts-library` that has no sign-in and is never scanned.

See the [design record](../adr/followed-shows.md) for the reasons.

## Bestseller lists

The `bestsellers` plugin sells nothing and has no account. It publishes
bestseller lists and store charts as Discover shelves, one shelf per list
in rank order. Each source is off until you turn it on:

```sh
bookclerk plugins config set bestsellers aba_enabled true
bookclerk plugins config set bestsellers apple_enabled true
bookclerk plugins config set bestsellers apple_country gb       # optional; us by default
```

- **Indie Bestsellers** (`aba_enabled`): the American Booksellers
  Association's nine national lists, weekly.
- **Apple Books charts** (`apple_enabled`): the top 100 audiobooks, paid
  ebooks and free ebooks of one Apple Books country (`apple_country`:
  `us`, `gb`, `ca`, `au`, `nz`, `ie`, `de`, `fr`, `es` or `it`), daily,
  from Apple's published chart feeds. The charts name Apple's own ids, so
  the plugin reads each book's ISBN from its cover's file name. An ebook
  keeps that ISBN only when Apple's lookup of the ISBN answers the same
  book. An audiobook keeps it as named, and Open Library decides which
  work it belongs to. A book with no ISBN in its cover's name is left
  out.

> [!NOTE]
> The plugin reads only sources whose terms allow it. The New York Times
> lists are not offered: the Times closed its public APIs to new keys in
> December 2026 and retires existing keys from January 4, 2027. The
> Publishers Weekly, USA Today and Der Spiegel lists are not offered
> either, because their sites' terms forbid automated reading. Feeds
> are part of the plugin ABI, so an operator or another developer can
> still publish any list through a plugin of their own (see
> [Storefront feeds](../adr/storefront-feeds.md)).

Approve the plugin's network hosts before you enable it. The lists name
print and ebook editions, and the plugin sells none of the audiobooks a
chart names, so Discover looks each ISBN up in Open Library (the
`openlibrary` metadata plugin must be deployed) to find the work and its
audiobooks, then asks the stores that look ISBNs up about those
audiobooks. A new list fills its shelf over the following hours as the
lookups finish. See
[Store feed shelves](../internals/discovery.md#store-feed-shelves).

## Turning a store off

```sh
bookclerk plugins undeploy chirp
bookclerk plugins undeploy chirp --node <id>
```

The first command acts on this host, the second on another node of the
library. The deployment becomes `absent`, the reconciler stops the
running plugin, and the store's accounts and books stay in the library.

## Future stores

Research on candidates such as Kobo, Storytel and Downpour is in
[Store candidates](../contributing/research/source-candidates.md).

- New first-party stores implement `ContentSource`.
- Third parties can ship their own store plugins when the v1 protocol
  fits: plain fetch works today, while encrypted fetch is still
  first-party only.

## Next steps

- [Managing plugins](plugins.md): deploy, configure and update plugins.
- [Output and destinations](output.md): where acquired books go.
- [Stores](../guide/stores.md) on the Use Bookclerk shelf: the steps people follow in the
  web app.
