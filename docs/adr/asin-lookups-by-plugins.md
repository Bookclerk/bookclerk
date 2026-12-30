# ADR: Installed plugins find ASINs, ratings and reviews, not the core

- **Status:** Accepted (decided with the maintainer on 2026-12-30)
- **Date:** 2026-12-30
- **Related:** [Plugin account permissions](plugin-account-permissions.md),
  [Library data model](library-data-model.md),
  [Untrusted input and fuzzing](untrusted-input-fuzzing.md)

## Context

A book bought at Libro.fm or uploaded as a file has no ASIN, yet chapter
layouts and many details are looked up by it. The host found ASINs by
searching Audible's public catalog itself, with a client linked into
`bookclerk-enrich`. Discover asked the same catalog for listeners' ratings
and reviews. So one store was built into the core: its addresses, its reply
formats and its rate limits, reached from the host's own process rather
than a confined guest with a declared network grant. A build without the
Audible plugin still called Audible.

The catalog is not the only place that knows ASINs. Hardcover's records
and the Bookclerk catalog carry them too.

## Decision

1. **The core calls no store.** Only the Audible plugin links the catalog
   client. `scripts/check-store-free-hosts.sh` fails when a host links it
   or when the core names one of Audible's API addresses.
2. **The host asks every installed plugin that knows ASINs.** There is no
   lookup plugin of its own and no preferred one. Storefronts and metadata
   providers are asked, and their answers are scored by the same rules.
3. **A storefront says what it can answer.** `catalog.detailByAsin` means
   `catalogDetail` answers an ASIN and hits carry ASINs.
   `catalog.customerReviews` means `listReviews` answers. A catalog hit can
   also carry the narration rating, the story rating and the count of
   written reviews. The Audible plugin does not also become a metadata
   provider: a plugin that serves two kinds of entrypoint stays awake,
   while a storefront sleeps between calls.
4. **Work a plugin's answer makes unneeded is skipped.** Storefronts are
   searched first, because their records name the ASIN and the running time
   at once. A provider's search by title runs only when nobody named a
   candidate yet.
5. **The setting is `library.match_editions`.** It replaces
   `library.enrich_from_audible`, which named the store. There is no alias,
   because no version with the old name was released.

## Consequences

- Without the Audible plugin, fewer books get an ASIN, and a book without
  one gets no Audnexus chapters. Matching still works through any other
  plugin that knows it.
- An Audible plugin alone is enough to match books. A metadata provider is
  no longer required, but only a provider fills missing details.
- A match recorded by the old host search counts as one that asked other
  plugins, so unmatched books are asked about once more.
- `listReviews` replies hold text strangers wrote, produced by a guest, so
  the host bounds and checks them (fuzz target `customer_reviews`).
- Links to a product's store page are still built in the host for the
  stores it knows. That is not a call to a store and is left for later.
