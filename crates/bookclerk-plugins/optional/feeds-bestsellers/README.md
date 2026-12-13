# Bestseller lists

A catalog-only `storefront` plugin (id `bestsellers`) that sells nothing
and publishes bestseller lists and store charts as Discover feeds. It runs in
`workerd` and reaches only the hosts of the sources turned on.

Each source is a setting, off until the operator turns it on:

- **New York Times** (`nyt_enabled`, with a Books API key in
  `nyt_api_key` from [developer.nytimes.com](https://developer.nytimes.com)):
  hardcover and paperback fiction and nonfiction, and young adult
  hardcover, from `api.nytimes.com`. The API takes the key only as a query
  parameter. Check that the API's terms fit how you use the library.
- **Indie Bestsellers** (`aba_enabled`): the American Booksellers
  Association's nine national lists, read from the IndieBound list page
  at `www.indiebound.org`.
- **Apple Books charts** (`apple_enabled`, country in `apple_country`):
  the top 100 audiobooks, paid ebooks and free ebooks, read daily from
  Apple's published chart feeds at `itunes.apple.com`. Entries carry
  Apple ids only, so the ISBN comes from the cover's file name: an ebook
  keeps it only when Apple's lookup of the ISBN answers the same Apple id
  (one lookup per chart), and an audiobook keeps it as named, for Open
  Library to place.

The plugin answers `health`, `listFeeds` and `readFeed`; the SDK defaults
refuse every other storefront method, and the Accounts page does not
offer it (`portalAuthMode` `none`). Each list is one page of up to 100
entries in rank order. An entry is an edition named by its ISBN-13
(print, ebook or audiobook): since this store sells nothing, the host
records every entry as a work recommendation, places it under its work
through the metadata providers (Open Library), and asks the storefronts
that look ISBNs up about the work's audiobooks. See
[Storefront feeds](../../../../docs/adr/storefront-feeds.md).

Every reader is sans-IO and fuzzed against its seed corpus in `fuzz/`
(`test/fuzz.test.ts`).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/feeds-bestsellers
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
