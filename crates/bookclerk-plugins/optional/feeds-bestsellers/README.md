# Bestseller lists

A catalog-only `storefront` plugin (id `bestsellers`) that sells nothing
and publishes weekly bestseller lists as Discover feeds. It runs in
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

The plugin answers `health`, `listFeeds` and `readFeed`; the SDK defaults
refuse every other storefront method, and the Accounts page does not
offer it (`portalAuthMode` `none`). Each list is one page of up to 100
entries in rank order. An entry is a print edition named by its ISBN-13:
the host records it as a work recommendation, places it under its work
through the metadata providers (Open Library), and asks the storefronts
that look ISBNs up about the work's audiobooks. See
[Storefront feeds](../../../../docs/adr/storefront-feeds.md).

Both readers are sans-IO and fuzzed against their seed corpora in
`fuzz/` (`test/fuzz.test.ts`).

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
