# Hardcover metadata provider

A `metadata` plugin (id `hardcover`) that answers book lookups, title
searches and edition placement from [Hardcover](https://hardcover.app). It
runs in `workerd` and reaches only `api.hardcover.app` and the Bookclerk
sign-in relay, `link.bookclerk.app`.

Hardcover's API runs every request as a Hardcover account, so the plugin
also has a `storefront` entrypoint that links one. An administrator links
an account from Accounts, which signs in through the relay with OAuth and
PKCE and ends with a code the relay shows and the person types into the
plugin's own page (see
[Sign-ins finish where they started](../../../../docs/adr/sign-ins-finish-where-they-started.md)),
then picks it in the plugin's **Lookup account** setting. The host hands
that account's sign-in to each metadata call, refreshes it ahead of
expiry, and stores Hardcover's rotated refresh token. Linking asks for
`read:catalog`, `read:me`, `read:library`, `write:library`,
`write:reviews` and `offline_access`. Without a lookup account the plugin
stays up and every call fails as unauthorized.

A patron who links their own account gets their shelves synced through
the storefront's `readPersonalState` and `writePersonalState` (see
[Store sync](../../../../docs/server/stores.md#store-sync)). The plugin
declares `personalMatch = identifiers` and a half-star `ratingScale`, so
the host sends the patron's titles with their identifiers instead of
product ids:

- A read finds each title's Hardcover book, by the book id kept from an
  earlier sync or else by its Hardcover edition id, ISBN-13 or ASIN (one
  request), then reads the account's `user_books` rows for those books
  (one request). Each row becomes an entry with the book id as
  `storeRef`: the status (1 want to read, 2 reading, 3 read, 5 did not
  finish), the rating in half stars, the review, and the start and finish
  days of the latest read.
- A write reads the account's rows for the changed books, then adds,
  changes or removes the `user_books` rows in one request and sets the
  latest read's dates in one more, and answers one outcome per change.
  When a book that had no read changes shelf and has dates to set, the
  plugin reads its row again first: a read Hardcover opened with the shelf
  change gets the dates, so one reading never shows twice.
  The host sends no change for a title it has no book id for. A rating,
  review or dates for a book on no shelf are refused (`not_shelved`),
  unless a finish day puts it on *Read*; they stay in Bookclerk and are
  sent once the book is on a shelf.
- One Hardcover book answers for one title: a second library work that
  finds the same book stays unmatched.
- Reviews are written to and read from `review_markdown`; Hardcover keeps
  no review headline.
- `listWantedTitles` lists the *Want to read* shelf, 50 rows a page in row
  order, which the host keeps in step with the patron's wishlist
  (`catalog.wantedTitles`). A page takes
  two requests: the shelf's rows, then their books with title, authors,
  cover and the ISBNs and ASINs of the five most used audiobook editions
  and, apart, of eight other editions. An answer with any GraphQL error
  fails the page, since a book missing from the list reads as no longer
  wanted. Wishes made in Bookclerk go on the shelf, and removed ones off
  it, through the reads and writes above.
- Linking turns the account's scan on, because each scan is what starts
  a sync; the scan lists no books.

Hardcover's status ids are not in its published schema; the ones above
are what its app uses.

Hardcover allows 5,000 query units a day per account. The manifest's
`[metadata]` table spends at most 40% of them on lookups (2 units for a
lookup, 1 for a search or an edition placement), so the rest stays free
for the person's own use; the host refuses calls past the share as rate
limited until the next UTC midnight.

- `lookup` takes ISBNs and ASINs (Open Library ids are ignored) and makes
  one GraphQL request for the editions they name, each with its book. The
  record describes the edition: its ISBN-13 and ASIN, title, cover,
  publisher, language, release date, carrier, audio length and narrators.
  The description, genres (Hardcover's `Genre` tags), series, rating and
  authors come from the book. Each credit carries the Hardcover author id
  (`storeContributorId`) and each series its Hardcover series id.
- `search` takes a title and, optionally, an author, runs Hardcover's book
  search, and keeps only hits whose title overlaps the one asked for. A
  hit is a book (a work), so its record carries no edition identifiers.
- `editions` places up to 50 ISBNs and ASINs with one request: each placed
  identifier's group lists its book's editions in the wanted carriers and
  the ISBNs of the book's editions whose carrier Hardcover does not record.
  Groups name no work identifier yet, though the `hardcoverBook` scheme
  now exists for it.
- `chapters` is not served.
- `health` answers without a request.

An edition's carrier comes from Hardcover's reading format, or, when that
is unset, from its written format ("Audible Audio", "Kindle Edition",
"Paperback"). An edition with neither is left out, since the host drops
records whose carrier is unspecified.

Hardcover rate-limits each token and counts the fields a query selects, so
each call makes one request and selects only what the record needs. A
`429` answer is reported as rate limited with its `Retry-After`. The API
terms forbid using its data to train large language models.

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/metadata-hardcover
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
