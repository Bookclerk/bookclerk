# ADR: Storefront feeds

- **Status:** Accepted
- **Date:** 2026-12-09
- **Related:** [Plugin capabilities v3](plugin-capabilities-v3.md),
  [Metadata claims and file sync](metadata-claims-and-file-sync.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md),
  [Library data model](library-data-model.md)

## Context

Discover needs lists that people already trust: newspaper bestseller
lists, the independent booksellers' lists, a store's own charts and
deals. A new library with no taste yet has nothing better to show.

Today the only such list is Chirp's deals, which the host reads through
`listDeals` and recognises by an origin string in `bookclerk-discover`.
That is store knowledge in the host, and it does not scale to lists from
sources that sell nothing, such as a newspaper.

Constraints:

- **Plugins, not host special cases.** Which lists exist, and how to read
  them, is plugin knowledge.
- **Identifiers only.** Most lists name print or ebook editions. The host
  must reach the audiobook through identifiers (ISBN, ASIN, Open Library
  ids), never by matching titles.
- **Untrusted replies.** A list is bytes from outside the host and gets
  the same validation and fuzzing as any guest reply.

## Decision

1. **Feeds are a storefront capability.** `ContentSource` gains
   `listFeeds` (the feeds the store publishes with its current settings)
   and `readFeed` (one page of a feed in rank order), gated by
   `CatalogCapabilities.feeds`. Each entry is a rank plus a `CatalogHit`,
   so identifiers, credits and covers arrive as they do for search.
2. **Catalog-only storefronts.** `PortalAuthMode.none` marks a storefront
   with no sign-in. The Accounts page does not offer it and the sign-in
   routes refuse it, so it never holds an account to scan or fetch from;
   the SDK defaults refuse the other storefront methods. A plugin that only
   publishes lists, such as a bestseller-lists plugin, is a storefront of
   this kind. No new entrypoint is needed.
3. **The host validates every reply** with a sans-IO check
   (`bookclerk_plugin_abi::feed`) and fuzzes it (`feed_reply`): bounded
   descriptors, unique feed ids, bounded pages, ranks that never go down,
   a real date and a cursor that moves.
4. **One shelf per feed, in list rank order.** Discover shows each feed
   as its own shelf, ordered as the list is, not re-ranked for the
   patron's taste. The patron's language rule still applies.
5. **Entries reach audiobooks through identifiers.** An entry's audio ids
   resolve directly; a print or ebook ISBN goes to metadata providers for
   the other editions of the same work, and storefronts price the audio
   ids they return. Each link is a claim through the claims resolver. An
   entry nothing resolves stays off the shelf until a later pass finds
   it. This step is deferred: today only audio entries reach a shelf,
   matched by store edition, and print and ebook entries are skipped.
   The later step records entries as works through the book model, with
   one shelf per format.
6. **Store lists move onto feeds.** A storefront publishes its deals and
   charts as feeds; `listDeals` stays in the append-only schema but is
   superseded.

## Consequences

- A plugin author adds a list by implementing two methods; the host
  needs no change per source.
- A catalog-only storefront needs only `health`, `listFeeds` and
  `readFeed`; the SDK defaults refuse the rest.
- Until decision 5 lands, lists of print books reach no shelf. After it,
  they reach the shelf as far as the identifier lookup reaches. With Open Library as the only free work grouping,
  coverage starts partial.
- Feed entries travel through Discover's store-call cache (one call per
  feed per refresh interval: no more often than daily, using the declared
  interval up to 30 days; the rank kept as the hit's rank hint); only the feed
  descriptors get a table of their own (`store_feeds`). A shelf matches
  recommendations to entries by store edition, so cards that merge several
  editions keep their place.
- A feed shelf reads as its list: no series cap and no first-screen
  de-duplication against earlier shelves.
- Sources with terms that forbid automated access stay out; each source
  in a first-party plugin is a setting the operator turns on.
