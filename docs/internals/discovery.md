# Discovery design

How Discover finds and ranks books. For using Discover and the wishlist, see [Discover and wishlist](../guide/discover.md).

Bookclerk’s discovery stack turns **local taste** (owned library + listening)
into **unowned storefront candidates**, then ranks those with embeddings and
heuristics. Operator-facing surfaces ship first; the schema is ready for
Connect-portal identities later.

## Goals

1. **Discover unowned titles** from storefront catalogs (Libro related books,
   Audible public search / series ASIN, Chirp GraphQL related/series/author/
   deals, GraphicAudio Magento series + related), not only from the owned library.
2. **Evaluate** those candidates against local ownership, listening, ratings,
   and embeddings.
3. **Personal wishlist** (store-agnostic) with a **global request queue** ranked
   by how many users wishlisted the same work — including one-click from Discover
   cards and catalog search.
4. **Suggest where to buy** once a candidate is known.
5. Stay fit for a **cheap VPS** (≈1 vCPU, 1–2 GB RAM): no separate vector DB;
   embeddings score remote candidates locally.

## Candidate generation (storefronts first)

```mermaid
flowchart LR
  Seeds["Local taste seeds<br/>finished, rated, listening"] --> Expand["Storefront expansion<br/>Libro.fm related audiobooks<br/>Audible series, author, narrator, similar titles<br/>Chirp related, series, author, catalog, deals<br/>GraphicAudio Magento related, series, search"]
  Expand --> Score["Local scoring<br/>filter owned<br/>embedding similarity<br/>author and series boost<br/>purchase hints"]
```

Owned library rows are **seeds**, not the candidate pool. Open wishlist items
merge into the personalized Discover feed (and the shared global queue).

Chirp and GraphicAudio expansion prefer seeds already owned on those sources
(Chirp product id → `relatedAudiobooks`; Magento product id → related block +
series page). Series / author signals from any seed can still query Chirp or
Magento when the catalog has a match. GraphicAudio series-set SKUs are
**included by default**; set `exclude_graphicaudio_series_sets = true` to drop
them. Lists a store publishes as [feeds](#store-feed-shelves), such as
Chirp's top and free deals, are read in the store fetch once per the
interval each feed declares (daily at most often, 30 days at the longest).

Listening taste is **optional** and **provider-agnostic**. Integrations that
support listening sync (Audiobookshelf today; third-party plugins via capability
`sync_listening`) write into the shared `listening_progress` table, one row
per listener and work (see [Listening sync](../server/integrations.md#listening-sync)).
The hours a patron listened are kept apart, for the [stats](../server/stats.md).
Discover reads each row's authors and library title through its work. Ranking never
calls those adapters — if no listening data is present, or you pass
`--no-listening` to the CLI, discovery still runs on owned-library taste
alone. The CLI scopes with `external_user_id` and/or `--listening-provider` for
multi-user or multi-integration libraries; the daemon scopes each stored feed
to its person (see [Precomputed shelves](#precomputed-shelves)).

## Precomputed shelves

The daemon never builds shelves while a page waits. Each person (the
operator, a household user, or a portal identity) has a **subject key**
(`operator`, `user:{id}`, `portal:{id}`) and two stored layers:

1. **Candidates** (`discover_candidates`): a `discover_candidates` job seeds
   from that person's own taste (books on the store accounts linked to their
   identities, household books they have listened to, their listening and
   their open wishlist, with book and wishlist seeds alternating so each
   store's call budget reaches both, and the books of each
   [taste axis](#taste-axes) taking turns so it reaches every interest)
   and asks **every
   deployed storefront**, not only the stores they have accounts with.
   While a person has fewer than five books and listens of their own, the
   rest of the household's books **blend in** at half weight or less
   ([less with each book of their own](#my-taste)), behind their
   own, with the household's listening to those books at the same weight:
   a first wish or book adds to the shelves they already had instead
   of replacing them, and the household drops out once their own taste can
   stand alone. A person with no signal of their own yet (and the operator)
   seeds from the household as it stands. With fewer than five seeds in
   all, each store is also asked for a fixed set of **starter genres**
   (Science Fiction, Fantasy, Mystery & Thriller, Romance, History &
   Biography, Self-help) through its catalog search, as far as its call
   budget reaches, so a new library still gets shelves.
   Every taste is also browsed by **its own genres**: each seed's genre
   labels are resolved to the library's genre vocabulary the way a work's
   genres are (genre facet only), and each genre and its parents count
   once per seed, the strongest seeds weighing most. A genre counts only
   when at least a tenth of the seeds that have genres (and two of them)
   carry it, so a label a store files a handful of books under, such as
   Audible's "Paranormal & Urban" on a cyberpunk novel, does not steer the
   shelves. A more specific genre is browsed instead of its parent while
   it carries at least half the parent's weight, a broad root genre
   (Fantasy, Romance) only when none of its children counts, and never two
   related genres. Each store is asked for the popular titles of the three
   strongest through the same catalog search. Without this a store's titles
   come only from what it relates to single books. A store is asked one of these genres after every second
   seed, so with the default budget of 32 calls and four stores each store
   answers for its deals, five seeds and two genres. The titles join the
   ranking like any other candidate and fill the same
   "Popular in {Genre}" shelves as the starter genres. A title that looks
   like a compilation of books sold on their own (a box set, an omnibus,
   "Books 1-3", a complete series or trilogy) is left out of the shelves,
   since it repeats books they already show, also when only the subtitle
   says so ("Books 17-24"); search still lists it.
   Every title a store returns goes into the **shared listing pool**
   (see [Shared listing pool](#shared-listing-pool)), and the person's
   `discover_candidates` rows are references to those listings plus what
   is personal to them: the seed that found the title, how the store found
   it and the starter genre. Rows are kept per storefront plugin instance
   (a source that runs no instance uses its plugin id), so two instances of
   one storefront, such as two accounts or two marketplaces, keep their own
   rows instead of replacing each other's. A store that does not answer, or
   answers only in part, keeps its earlier rows, except titles browsed for
   a genre the fetch no longer browses: once a taste has five seeds, the
   starter genres it browsed while thin leave with their shelves.
   A storefront deployed only on other nodes is asked there: the subject's
   job asks the stores this node runs, then queues one `discover_candidates`
   job pinned to each other store's plugin instance, which routing sends to
   a node that runs it (when the job queue is full, the subject's job fails
   after its other work so a retry queues the rest). Each pinned job saves that store's rows and queues
   the subject's ranking 5 s later, so several stores finishing together
   fold into one ranking. Rows of a store no node deploys any more are
   dropped when the subject's job runs, so a retired store's titles leave
   the shelves.
   `storefront_max_remote_calls` is split across all deployed stores, on
   this node and the others, so all stores
   together never make more calls than it allows (deals count as one call,
   and a store whose share is zero is not asked). The first claim saves
   allowances in stable instance ID order.
   An uncached call reserves a durable slot before it reaches the store,
   including one slot per uncached title sent for pricing. A source can
   implement batch pricing as a separate request for each title. A timeout
   or lost response keeps the reserved slots spent across retries. Job
   retention keeps the subject fetch and its spent slots while a pinned
   store is waiting or running. The next retention pass can remove the
   expired fetch and its slots after the last pinned job finishes.
   An answer from the 24-hour cache is free, so
   a new wish is asked about on top of the books whose answers are cached
   instead of pushing their titles off the shelves.
   Stores run concurrently, each call has a 10 s timeout, a store stops
   starting new calls 20 s into a fetch and saves what it has, and each store's
   rows are saved as that store finishes, so one slow store never discards
   the others. A save upserts the store's new rows, then deletes its rows
   that fetch did not return. It sends them as a few atomic host batches,
   each as large as the database plugin's `maxStatements` and
   `maxRequestBytes` allow, not one statement per row and not an interactive
   transaction, which the external database plugins refuse. The delete
   rides in the last batch, so a reader can briefly see part of a store's
   new rows beside its old ones. A store whose calls all fail or come back empty keeps its
   previous rows, since a plugin adapter can report a guest failure as an
   empty answer. A store with an answer that had a title the pool could not
   place this time keeps its previous rows beside the new ones, so that
   title is not dropped until a complete fetch replaces them. The
   finished fetch is recorded in `discover_fetches`, so a fetch that found
   nothing new still counts as fresh for a day.
2. **Feed** (`discover_feeds`): when the fetch finishes it admits a
   `discover_feed` job, which ranks the stored candidates into shelves with
   no network calls and stores the result. It uses only candidates fetched
   for the person's current seeds (their own, or the household's), and none
   when `discovery.storefront_candidates` is off. A feed wider than one
   cell or statement of the database plugin (the stored feed may reach
   512 KiB, and an adapter's cells may be as small as 64 KiB) is stored in
   `discover_feed_parts` pieces that the feed row names by version.

   The fetch reads the library once: the taste and the set of titles the
   library already holds (by ASIN, ISBN and store product id, used to keep
   owned titles out of the candidates) come from the same read. The read
   is one title per **work** the library holds, built from holdings,
   listings, editions and works (a book held on two accounts or from two
   stores counts once). Finished
   flags, ratings and tags come from each user's own state on the work
   (`user_title_state`): a person's own books carry theirs, and household
   books carry everyone's merged (finished when anyone finished it, each
   rating the mean of those who gave one). A work a person finished, rated
   or tagged counts as one of their own books, so a user with no portal
   identity or linked store account still gets a taste of their own once
   they have any. A portal visitor with no user has no stored state.

   The fetch then stores what the ranking needs from that taste as a new
   generation in `discover_taste_generations`, which `discover_tastes`
   names as the person's active one ([Storage](#storage)): the languages they listen in,
   the authors, narrators, categories and series they like with their
   weights, the works whose embeddings make up the similarity centroid
   (open wishes among them),
   and the shelf titles' context (wish titles and the stores they have an
   account with included). The person's [taste profile](#the-taste-profile)
   is stored beside it by the same write. The ranking reads that row instead of the
   library, so its cost follows the person's candidates, not the size of
   the library. It checks the candidates it ranks against the library by
   their ASINs, ISBNs and product ids only. Like a stored feed, the row is
   one cell, written as one bind of one statement: a taste whose JSON would
   pass 128 KiB, or what the database's statements carry less 1 KiB for
   the rest of the generation's row, keeps only its heaviest
   entries, which move a score the most, and its first wish titles. The
   profile is never cut. A ranking with no stored taste, one built
   before an [input revision](#input-revisions) moved, or one whose
   profile cannot serve it (see
   [when a profile is built again](#when-a-profile-is-built-again)),
   loads the taste from the library and stores it again. Every [taste event](#taste-events) queues a fetch, which
   stores a fresh taste (also with `discovery.storefront_candidates`
   off, when the fetch calls no store). A taste more than a day old is
   also built again, as a backstop for the few writes that move no
   revision.

   Both steps read through the database plugin's streamed result path
   ([SQL contract](../plugins/sql-contract/v1.md#streamed-results)), so a
   page of candidates or a stored feed larger than one inline 256 KiB
   result still arrives whole. Against a database plugin without streamed
   results, the ranking halves a page of candidates when its result would
   exceed the inline limit (`maxResultBytes`). A stored feed is one cell,
   and the plugin counts a row as JSON, where each quote or backslash in
   the feed takes two bytes.
   So the stored feed keeps **card references**, not whole cards. Each card
   keeps what is personal to the person (its shelf, order, score, reasons,
   shelf tags, prices and wishers) and its identity (title, authors,
   series, store editions). The catalog metadata that the person's
   candidates' listings hold in the pool (description, cover, subtitle,
   publisher, length, date, genres, language and narrators) is left out
   and joined back from those listings when the page reads the feed, in
   chunks that stay under the inline result limit. A field is left out only
   when that join gives it back unchanged: metadata merged in from another
   store edition is left out when that edition's listing gives the same
   value, and stays on the card when none does. A card with no
   stored candidate, such as a wish, keeps its metadata. A fetch that
   changes candidates before the page reads the feed changes what the join
   fills in: an updated row shows its new metadata, a removed row lets
   another edition's row fill the field, and a field no row holds stays
   empty until the ranking that fetch queues replaces the feed.
   `GET /api/discover/status` needs only whether a feed exists and when it
   was ranked, so it reads the feed without the join.

   A title on several shelves is stored once: the feed keeps a list of
   distinct cards, and each shelf names its cards by their place in it
   (`refs`), so a shelf of 200 titles costs 200 small numbers where its
   titles repeat other shelves'.

   The stored feed carries a format number (4 since cards are stored once).
   A feed in another format, such as the whole cards an older release
   stored, reads as missing and is ranked again. The ranking job logs the
   stored feed's size and card count (`stored discover feed`). As a
   backstop the stored feed is kept under 512 KiB in that escaped form: if
   it is ever larger, every shelf is first cut towards the 20 titles a row
   shows (a quarter at a time), then each card keeps three reasons and
   drops `seed_categories`, then long descriptions left on cards are
   shortened to 300 characters, then every shelf is cut to its best items
   (down to four), and last the final shelves are dropped. A shelf's
   `total` follows each cut, so See all never promises titles it lost.
   Writing a
   feed replaces the old row without reading it, so an old feed that is too
   large to read cannot block its replacement.

   Beside its shelves the stored feed records what it was scored by
   (`scored`):

   | Field | Changes when |
   | --- | --- |
   | `profile_revision` | A new taste is published for the subject (`discover_tastes.revision`) |
   | `choices_revision` | The person sets an axis to count more or less (a digest of those choices; renaming an axis does not change it) |
   | `ranking_policy` | A release changes how evidence becomes scores (`RANKING_POLICY_VERSION`) |
   | `inputs` | The [input revisions](#input-revisions) the ranking read before it read anything else: the person's choices, what patrons may see, and the evidence people give |

   The record is used twice.

   **When the feed is stored.** The statements that write the row check
   that the three decision revisions still read as `inputs` has them and
   that the subject's active taste is still `profile_revision`
   (`put_discover_feed_if_current`). A ranking that started before a
   choice, a rating, a wish, a visibility change or a newer taste
   therefore stores nothing, whichever ranking finishes last: an older
   ranking cannot overwrite a newer one. It is run again, three times at
   most; after that the job ends with `overtaken` in its summary and the
   stored feed is as it was.

   **Before a ranking.** The record also names the ranking options it was
   ranked with (`ranked_with`, a digest of the card limit, the vector
   space with its model, revision and packs, the region, the listening
   scope and the storefront and GraphicAudio switches) and what the pool
   showed on its cards (`shown`, a digest of each card's catalog
   metadata, length, price and count of pooled rows as the candidate
   pool held them, so a deleted row counts as a change too) and every
   candidate it read (`candidates`, a digest of each candidate row of
   its seed scope as the ranking saw it, authors, series and current
   prices included, shown on a card or not, in the order it merged
   them) and the wishlist queue it read (`queue`, a digest of every
   queue entry with its store editions and prices) and the store feed
   shelves it read (`feeds`, a digest of each feed's heading and the
   ranks of the store editions it lists, in shelf order, so reordered
   feeds count as a change). A
   ranking first reads the stored feed: when
   its `inputs` equal the input revisions as they stand now (all five,
   the library's and the catalog's included), the active taste is still
   `profile_revision`, activated at those revisions and less than a day
   old, the policy and the options digest alike, no candidate fetch
   finished since, the pool shows the cards as `shown` says
   (a cover changed, or a price aged out of the pool, moves it), the
   candidate rows digest as `candidates` says (a row written, changed or
   deleted, or any edition's offer aging out, moves it, so rows a fetch
   wrote before it stopped partway are ranked once and then count as
   read), the wishlist queue digests as `queue` says (a wish's store
   price can move with no taste revision), the feed shelves digest as
   `feeds` says (another patron's fetch can refresh a feed's ranks), and
   none of the feed's cards is a book the library
   holds now (a purchase moves none of those revisions, so the cards are
   checked by ASIN, ISBN and product id as a ranking checks them, and
   by work, so another recording of a shown work counts as held too),
   ranking again would store the same feed. It ranks
   nothing and writes nothing, and the job's summary says `unchanged
   inputs, not ranked`. A feed that records no `ranked_with`, `shown`,
   `candidates` or `queue` is ranked.

   A ranking whose embedder failed or ran out of time stores its feed
   without some similarity scores, and records up to eight of the texts
   that had no vector (`missing_vectors`, by text hash, the first in the
   order they are embedded). Such a feed is ranked again when the node
   ranking it can embed in the serving space, or when one of those texts
   has a vector by now. A node without the model reuses it until then. A
   feed that had every vector records none and stays reusable.

   **When nothing on it changed.** A ranking that does run compares what
   it stores with the stored feed, the record left out, and what the pool
   shows on the cards with the stored `shown`. When the shelves, cards
   and heading seeds are the same and the pool shows them alike, the feed
   is still stored (its
   record names the newer revisions) but the Discover live topic is not
   bumped and the job's summary ends `shelves unchanged`, so open pages
   do not read it again. Equal scores rank in a fixed order (by work,
   then store edition), so the same inputs always store the same shelves.
   When one job ranks more than once (a fetch finished during a pass),
   each pass that changes the feed warms covers and bumps the topic as
   soon as it stores, so a later pass that skips or fails cannot lose it.

   **When the feed is read.** `GET /api/discover/recommendations` and
   `GET /api/discover/status` compare the record with the revisions and
   the taste as they are now (`feed_standing`), with two small reads:

   | The feed is | When | The page |
   | --- | --- | --- |
   | Current | Nothing it records moved | Shows it |
   | Outdated | The taste, a choice, the evidence or the policy is newer | Shows it as `refreshing` and queues a ranking |
   | Withheld | A visibility rule or a membership changed since, or the feed has no `inputs` | Shows no feed (`preparing`) and queues a ranking |

   So a feed ranked before a change is ranked again whether or not the
   event for the change arrived, was delayed or was folded into another.
   A withheld feed is not shown to anyone, because a card or a reason on
   it may come from a book that is now hidden; the cards of a feed that
   is shown are still filtered by the caller's scope on every answer.
   The catalog's two revisions are not compared here: a scan moves them
   constantly, and the next ranking builds the taste again when they
   moved. A feed stored before `inputs` was recorded reads as withheld
   and is ranked again once.

   A catalog change can still hide a work under a scope that did not
   change: a tag, genre or explicit flag added to it. So each shelf
   whose heading names a work, an author, a narrator or a genre records
   the library works the heading comes from (`seeds` in the stored feed,
   at most 32 per heading, never sent to the page). On a scoped answer,
   a shelf goes when the library holds every one of those works and the
   caller's scope hides them all (`drop_hidden_seed_shelves`), before
   the first screens are handed out again across the shelves left, so
   a dropped shelf claims none of their titles. A heading
   also named by something that is not a library work, such as a listen
   with no work, records none and stays. So does a wish for a book
   nobody holds, which has no row for the scope to judge.

> [!NOTE]
> A candidate fetch asks the storefronts deployed on the node that claims
> it. In a library that splits storefronts across nodes, stores deployed
> only on other nodes are not asked yet.

Storefront answers are cached for 24 hours in `discover_store_calls`, keyed by
a hash of the storefront plugin instance (or the plugin id of a source that
runs no instance) and the request, so people whose seeds overlap share one
call, and two instances of one storefront never share an answer. The cache stores the parsed answer, not the store's raw reply: the
listings it returned, in order, in `discover_store_call_hits`, each with how
the store found it and its rank. Failed and empty answers, and answers none of whose titles could be stored,
are not cached, except an empty store feed and an ISBN a store does not
sell, whose empty answers are kept.

A new answer is staged beside the cached one. Each write puts its own token
on the call (`staged`), inserts its hits under that token (`writer` in
`discover_store_call_hits`), and in one last statement makes that token the
call's `writer`, with the new fetch time. Readers follow the call's
`writer`, so a write that is cut off part way leaves the earlier answer
whole and as fresh as it was. Hits and the switch apply only while the call
still carries the write's token, so two members refreshing one call at once
never leave a mix of both answers. Hits no call names any more go with the
call's next write or the daily prune.

`kind` says how long the prune keeps an answer: `daily` for a day (a store
feed's for 32 days), and `edition_lookup`, what a store sells under one
ISBN, for 32 days.

A fetch reads the cached answers of every call a store's budget can reach,
and the listings they name, in a few batched reads before it makes any
call. An answer it makes and caches is reused by a later call in the same
fetch with the same key.

### Edges from the pool

Before it calls a store, a fetch answers what it can from edges the pool
already holds. A seed whose store listing has a [related list](#catalog-fill)
read within 30 days (`RELATED_MAX_AGE`) is answered with that list, in the
store's order, as if the store had answered its expand call; the books of
the seed's series that the store sells in the same track (expression kind
and language) and the same marketplace, up to 12, follow it. Only a
listing in the seed's own marketplace (or one that names none) answers
it, so another market's products and prices never stand in.

A wishlist seed names no store product. It is answered the same way
through its work: the store's listing of the wished work, in a recording
the wish accepts (its kind, abridgement and language; any audio when the
wish names no edition), preferring the edition wished for. A wish whose
work the store does not list, and one Bookclerk knows no work for, is
searched for at the store as before. A wish's ISBN is never taken for a
store's product id.

These answers go into the fetch's
answer cache, so they cost no call from the store's budget, and each hit
names where it came from (`related to "<title>"`, `series ("<series>")`).
A seed with no fresh related list is asked as before.

The genres a taste leans to are filled from the pool too
(`pooled_genre_rows`). A store answers a genre with its 24 most popular
titles, most of which may not suit the person, while the pool holds every
listing any earlier answer named. Each fetch reads the store's pooled
audiobook listings of each of those genres, most rated first, at no store call: the
database narrows them by the names of the genre and of the genres below
it, and each listing's genre text
is then resolved to the [genre vocabulary](#precomputed-shelves), so a
narrower genre counts as well. A broad label of two genres ("Science
Fiction & Fantasy") counts for the one the listing's other labels name.
Up to 48 a genre and store
(`POOL_GENRE_TITLES`) that the store did not name itself, that the library
does not hold and that are in the reader's languages join the candidates
with the origin `also listed in <genre>`. They are there to fill the shelf
with what fits, so once the taste is known they show only when their fit is
measured and high enough (see [off taste](#precomputed-shelves)). A store
that is not asked in a fetch, or does not answer, keeps the rows it had, and
what the pool brought stays when the pool cannot be read.
The starter genres of a thin taste are not filled this way: there is no
taste yet to choose by.

### Shared listing pool

Catalog data has one home: the library model's `store_listings`
([ADR](../adr/library-data-model.md)). When a store answers a Discover call,
each title is resolved into the library the way a scanned title is (shared
identifiers first, then the work's identifiers, then the work-level match on
title, authors and kind), so it gets a work, an expression, an edition and a
listing row. The listing has **no holding**, so the library does not own
it, and a later scan of the same product finds the same listing and only
adds its holding. Work identity always comes from that resolution, never
from comparing display text. Two stores' listings share an expression only
when kind, language, abridgement and narrators are known and equal on both,
so the resolver compares languages by their ISO 639-1 code (one store's
"English" and another's `eng` or `en-US` are one language), and the Audible
catalog reports abridgement from each product's format type.

The rows an answer's titles are resolved against (stored listings,
identifiers, editions, expressions, works and the work-level matches) are
read once for the whole answer, in a number of reads that does not grow with
the answer, instead of once per title. A title is resolved from those rows
unless an earlier title of the same answer wrote something that bears on
it: the same product, a shared identifier, the same work-level match, or a
work, expression or edition the earlier write touched. Such a title reads
its own rows, as every title did before.

The titles' writes share batches too. Each title planned from the answer's
rows keeps the guarded statements of its own link (the guards that make a
write answer `retry` when another writer changed its rows first), and the
statements of many titles go to the database plugin together, in batches
sized from its limits, followed by their credits; the reply's outcome row
for each title says whether its link took. Before a title that reads its
own rows, the links planned so far are written, so that read sees them. A
title whose guards held its link back is linked again on its own, reading
its own rows. An answer of 60 new titles costs about 10 write batches,
where each title once cost two.

The store's own text for the listing is stored on the row as parsed
columns: subtitle, authors and narrators as the store prints them, series,
the whole synopsis (never shortened), publisher, date, length, language,
cover, product URL, ratings and abridgement. What it costs is stored in
`listing_offers`, one row per listing and audience: `non_member` (what
someone without an account at the store pays) and `member`, each with the
price, the store's label, the currency and when it was quoted. The
`non_member` row also holds the usual price while a sale lowers it, when the
sale ends, and what the store says about credits. An older quote never
overwrites a newer one.

Each quote also goes into `listing_price_history`: one row per listing,
audience and stretch of time in which nothing changed, with when it was
first and last seen. A stretch last seen more than two years ago is removed
by the record retention pass ([Store prices](../adr/store-prices.md)).

A listing a store reported in the last day keeps its resolution and text,
and a new answer only refreshes its offers, so members whose tastes overlap
cost one resolution a day per title. A title that other writers kept
changing on every attempt is skipped and stays stale, so the next answer
resolves it again, and the answer that skipped it is not cached; any other
read or write failure fails the whole call. The pool keeps every store
record it is given, up to a size budget: `discovery.pool_max_listings`
(100,000 listings by default, at least 1,000). A `discover_candidates` job
(at most once an hour on each daemon) deletes listings over the budget,
those no store has reported for longest first, and only listings nothing
refers to: no holding, candidate, cached call, wish or resolution
override. A library under its budget deletes nothing. The edition and work
they made stay.
A new catalog listing emits no library event; a scan that later holds it
announces it with `holding_added`. A catalog answer that fills or relinks a
stored edition announces that change as a scan would.

The `discover_candidates` and `discover_feed` jobs are deduplicated per
subject (a pinned `discover_candidates` job per subject and plugin
instance), so a burst of triggers folds into
the job already waiting.

`GET /api/discover/recommendations` reads the stored feed and returns at once,
filtering the caller's hidden shelves and scope. Each shelf comes back cut to
its first 20 titles (`ROW_LEN`), with `total` saying how many it holds, so the
page's rows stay small however deep the stored shelves are.
`GET /api/discover/shelves/{shelf_id}` is a shelf's **See all** view: the same
stored feed, filtered the same way, but only that shelf, ordered by `sort`
(`best`, the stored order; `newest`; `price`, lowest member or list price on
the card, read as `best` for a patron who may not see prices; `shortest`;
`longest`) and cut to `offset` (at most 10,000) and `limit` (48 by
default, at most 96). A malformed id or query (an unknown `sort`, a
repeated parameter, a non-numeric number) is a 400; the request is read
by `parse_shelf_page_request`, a fuzzed boundary. Every id the ranking
makes fits it: a name's slug past 120 bytes is cut and ends with a short
hash of the name. It answers `next_offset` until the last page, the
ranking's `computed_at` and a `revision` of the whole shelf's order under
that sort for that caller, so the page stops adding pages once the order
changed (a newer ranking, or a catalog refresh that changed a date or
runtime) and offers to reload the shelf instead; it answers 404
when the caller's stored feed holds no such shelf (hidden, or replaced by a
newer ranking). Neither route ranks anything on the request. Its `state`
says what the page is seeing:

| `state` | Meaning |
| --- | --- |
| `ready` | The stored feed is current. |
| `refreshing` | The stored feed is shown while a newer one is built: a read found it stale, or a fetch or ranking for the caller is waiting or running (queued by a taste event or the Refresh button). The page shows an "Updating shelves" notice. |
| `preparing` | No feed yet (or the stored one does not decode); shelves are empty and the page shows placeholders. |

When a ranking job stores someone's shelves, the live socket's `discover`
topic changes and an open Discover page reads its feed again. Rows already
on screen are not replaced by that read: the page notes that newer shelves
are ready and shows them when the viewer presses **Refresh** or reloads.
A change of a scope, a role or a patron control moves the topic too, so an
open page reads its feed again and drops what the viewer may no longer see.
Only a page with no shelves yet, or one waiting on the ranking its own
Refresh or new preferred language queued, takes the new shelves as they
land; a read that answers ahead of the Refresh read, or one made because the
viewer hid a shelf, keeps the Refresh's intent. A read that finds
the feed withheld (`preparing` with no shelves, after the viewer's
visibility changed) clears the rows and the page reads again until the
new shelves arrive.

That empty answer can be missed, by a tab that was disconnected while the
new ranking landed. So every answer read from the stored feed carries
`visibility`, an opaque string that names what the caller may see: their
scope revision (`*scope`, or `all` for a caller with no scope) and whether
they see prices. A read whose `visibility` differs from the one the rows on
screen came with replaces them, and an open See all view reads its shelf
again. The revision is read before the scope is applied, so a change that
lands in between can only cause one more replacement. A newer ranking with no shelves is still noted as
ready. Adding or removing a
wish re-reads the wishlist, not the feed, so the wished card stays in its
row.
While the socket is down and the state is `preparing` or `refreshing`, the
page reads the feed every 4 seconds instead, up to 15 times. A `preparing`
page then keeps reading every 30 seconds until shelves arrive. With the
socket open, a `preparing` or `refreshing` page also reads every 30 seconds,
in case a write was missed or a live re-read failed. A live re-read that
fails is also retried 30 seconds later whatever the feed shows, so a `ready`
page does not keep stale shelves until the next change.

A read queues what is stale. It queues a ranking when the last fetch finished
after the feed was ranked. It queues a fetch when none has finished or the
last one is older than 24 hours.

The scheduler queues the daily fetch for every subject with a stored feed.
Deleting a user removes their Discover rows. A fetch or ranking still queued
or running for them deletes its rows instead of writing them back.

`GET /api/discover/status` reports whether the caller's shelves are stored
yet (and, as `updating`, whether a fetch or ranking for them is waiting or
running), and queues their refresh as a read would. Callers that must wait
on shelves, such as the hosted demo, poll it. Any signed-in caller can use
it, since it only reports the caller's own shelves.

`POST /api/discover/refresh` queues a storefront fetch (and the ranking
that follows it) for the caller now and answers with the same status. The
Discover page's **Refresh** button calls it: unchanged store calls answer
from the day's cache, so a refresh is cheap, and a fetch already waiting
absorbs the request. When the job queue is full the route answers `429`
and queues nothing, and the page shows the error.

### Watched prices

Every 3 hours each daemon looks for a watched book that a store deployed on
it is due to be asked about, and admits one `price_watch` job if there is one.
The job:

1. gathers the open wishes whose book the library lacks, and up to 60
   recommendations of each patron who asked to be told of their sales, all
   within each patron's scope and only for patrons who may see prices;
2. asks each store about the books that are due, 24 at a time and at most
   200 a day: a wished book after 20 hours, a recommended one after 68, and
   a book the store does not sell after 164. A stored price younger than 20
   hours counts as asked, and so does a question the store did not answer.
   When more books are due, wishes go first, the ones asked about longest ago
   before the others. The `price_watch.<PluginKey>` [lease](jobs.md) lets one
   node ask a store at a time; another node leaves that store to it;
3. compares the stored prices of every store with what each usually asks,
   and raises a [sale notice](../server/notifications.md#sales) for each
   patron with news, at most 30 books in one. A notice is stored only if the
   patron was told of no price since the job read what they know; else the job
   works out again what is still news.

`price_watches` holds when a store was last asked about a book, whether it
sells it and the product it named, for 30 days. That product says which
recording a wish without a product at the store is for, so one made before any
store sold the book is told of too. A wish that names only a title is for any
recording of its work: the listings of all of them count, and a store's search
results are compared with the work. Another wish's are compared with its
edition. `price_alerts` holds the last price each patron was told of per
store product and currency, for a year, with the price the patron waited for
and whether the store's sale is over.

`GET /api/wishlist` reads the same comparison for the caller's wishes and
answers `sale` on each wish whose book is on sale. It asks no store.
`PUT /api/wishlist/{uuid}/target-price` sets the price a wish waits for, and
`DELETE` clears it.

### Taste events

Shelves also refresh when someone's taste changes, without waiting for a
read or the daily fetch. The daemon registers one host consumer,
`host:discover`, on the [durable event outbox](jobs.md) for these host
events:

| Event | Published when | Discover queues |
| --- | --- | --- |
| `wishlist_added`, `wishlist_updated`, `wishlist_removed` | Someone wishes for a book, an open wish changes, or a wish is withdrawn or deleted with its user. | A fetch for the person who wished (their seeds changed), and a ranking for everyone else with shelves (wish counts changed). |
| `progress_synced` | A listening sync changed, for some stored row, whose it is, which owned book or work it matched, its authors, whether they started it, which quarter they are in, or whether they finished it. | A fetch for everyone with shelves. |
| `book_acquired` | The household acquires a book. | A fetch for everyone with shelves. |
| `holding_added` | An account or a branch comes to hold a listing. | A fetch for everyone with shelves. |
| `holding_removed` | An account or a branch stops holding a listing. | A fetch for everyone with shelves. |
| `progress_finished`, `rating_saved`, `rating_removed` | A patron finishes, rates or clears their rating of a book. | A fetch for that patron, when they have shelves. |
| `follow_added`, `follow_updated`, `follow_removed` | Someone follows a series or person, changes a follow, or stops following. | A fetch for that person alone (their [follows](#follows) are seeds), after 2 seconds. |

Every event but the follow events also queues one ranking of the shared
[request queue](#request-queue).

Each job it queues may only run 30 seconds later, so the changes of one
sync or one browsing session fold into a single job per person. The one
exception is the fetch for the person who wished: they are looking at the
page, so it may run after 2 seconds. The fetches
are cheap when little changed, because unchanged store calls come from the
24-hour cache. Apart from the person who wished, someone without stored
shelves is left to their first read.

A scan writes thousands of holdings, one event each. While a job queued for
an earlier holding still waits, a later holding needs nothing more, so its
delivery ends at once and only notes the listing for the store's
[catalog fill](#catalog-fill). A scan so costs one round of jobs, not one
per book.

A job that has already started may have read the data before the change,
so a change only folds into a job that is still pending. When the job the
consumer needs is running or has just finished (or the queue is full), the
delivery comes back 30 seconds later and queues again, up to 20 times. A
wish of the person looking at the page comes back after 5 seconds
instead, so a wish clicked while their fetch runs gets the next one soon
after.
A retry skips each person who already has a job of that kind admitted
after the event (waiting, running or finished), so with more people than
the queue holds, finished refreshes are not queued again ahead of the
people still waiting for room.
Every node registers the same consumer and the outbox delivers each event
once in the library.

A listening sync compares each row it writes with the row stored before it,
so a sync that reports only some people, or repeats what is stored, publishes
nothing, while a book finished, unfinished and finished again is three
changes. When one sync reports a row twice, its first stored state is
compared with its last.

A ranking job checks the newest candidate fetch again when it finishes. A
fetch that finished while it ranked had its follow-up ranking folded into the
running job, so the job ranks again, up to three passes in all.

A finish or a rating counts whoever recorded it: the patron, a store sync,
an import or a linked library. Each moves only that patron's own shelves.

A person's state from a linked library or branch
([State that follows the person](../adr/person-state.md)) needs nothing
of its own here. A received record is written through the same store
writes the web app uses (progress, bookmarks, title state, follows and
taste exclusions), so a follow still publishes `follow_added` and an
exclusion still moves the taste choices. Discover on each library reads
the person's state from that library's own tables, and no vector or
event crosses a link.

## Metadata gap-fill (Open Library compliance)

The `edition_match` job (see [Edition matches](jobs.md#edition-matches)),
`discover enrich-metadata` and `discover recommend` fill **low-volume
metadata gaps** on held editions (subjects / description / cover /
language) from the deployed metadata-provider plugins, such as
`openlibrary`. It walks editions that some account, patron or branch holds, a page
at a time by edition id, and writes what it finds to the edition's work
(description and subjects), its expression (language) and the edition
itself (cover). It is never a bulk catalog backend.

Per [Open Library API guidelines](https://openlibrary.org/developers/api):

- The `openlibrary` plugin identifies itself with its `contact_email`
  setting ([integrations](../server/integrations.md#open-library-audnexus-and-hardcover))
- The host spaces editions about 400 ms apart and stops after 25 per run.
  The job then waits a minute before its next 25.
  It reads the library a page at a time and stops reading once the run's
  requests are spent
- An edition with an ISBN is looked up by ISBN; one without is searched by title
  and author, and only a result with the same title (ignoring case and
  punctuation) and one of the book's authors is used. A record that credits
  no author is not. A book with neither an ISBN nor an author is not asked
  about. The first record that fills a gap wins, and the work only takes the
  fields it lacks
- Only editions with a gap are asked. The work, expression and cover are
  written first, each taking only the fields it lacks, and the edition is
  marked last (`enrich_source` `metadata:<provider>`). A failure before
  the mark keeps whatever was already written and leaves the edition
  unmarked, so a later run asks again while any of its gaps is still open
- An ask that leaves gaps open is recorded in `edition_enrich_attempts`:
  `unmatched` when no record matched or filled a gap, `partial` when the
  record filled only some. Such an edition is not asked again for 30
  days, or until the deployed providers change, so titles that never match do not spend every run's 25 requests
  ahead of titles that would, and a partly filled title is asked again
  later for the rest. After an ask that some provider failed the wait is 7
  days. One that every provider failed is not recorded, so the next run
  asks again
- A record whose credits carry the provider's own author ids
  (`Credit.storeContributorId`; the `openlibrary` plugin reports Open
  Library author keys such as `OL26320A`) attaches each author's id to
  the person of the same name that the edition's work credits as an
  author (never a narrator or translator of that name), under the provider's
  plugin key as the scheme and no marketplace. When another person
  already holds the id, the work's person merges into them, as a store id
  joins people ([Series and contributor identity](../adr/entity-identity.md)),
  so one author's works join across stores. A record that lists several
  ids for one name gives them all to one person. A name the work does not
  credit attaches nothing
- With no provider deployed, nothing is read or asked
- For bulk data, use [monthly dumps](https://openlibrary.org/data), not the API

WorldCat remains reserved (API key + ToS).

## Embeddings

The host loads no model. Models run in plugins and are called through
one router (see the [model plugins ADR](../adr/ai-models.md) and
[Model plugins](../plugins/abi.md#model-plugins)).

Discover ranks with the model the library chose for text embeddings
(`@library/text-embeddings`) once that model has embedded every work.
Until then, and on a library with no model plugin, it ranks with the
**local-hash** stand-in (`local-hash-v1`, 384 numbers): a hash of the
words of a text. The stand-in needs no download and no extra runtime, and
it carries no meaning, so two books score alike only when their texts
share words.

The [embedding model benchmarks](embedding-benchmarks.md) record what a
real model adds, and compare MiniLM with newer and multilingual models on
taste quality, memory and speed.

### Vector spaces

A **vector space** is a model and one revision of it. The stand-in is a
space of its own. Two vectors are compared only inside one space, so
every row of `embeddings` is stamped with:

| Column | Meaning |
| --- | --- |
| `model` | `@<plugin>/<model>`, or `local-hash-v1` |
| `revision` | The digest the model listed when it made the vector (empty for the stand-in) |
| `packs` | The language packs loaded then; recorded, not part of the space |
| `text_hash` | SHA-256 of the text the vector was made from. A work's row carries the text format before it (`4:` and the hash): a work's vector is written over in place, so while a release that changed the format embeds the library again, both formats sit in one space, and a [taste profile](#the-taste-profile) uses only works stamped with the current one. A work whose vector folds in a [plot summary](#plot-summaries) adds `+n` and the hash of the summary's stamp. A `narrative` row holds the summary's provider, language and revision instead (`wikipedia en:1234`), and a `transcript` or `section` row the write id of the transcript it was made from |

A row is one of five kinds:

- `work`: the vector of a library work, keyed by the work's id.
- `text`: the vector of a text that is not a work (a store candidate or a
  wishlist entry), keyed by the hash of the text. Everyone whose ranking
  meets the same text reads the same row, so a candidate is embedded
  once for the whole library.
- `narrative`: the vector of a work's plot summary, keyed by the work's
  id. It is folded into the work's own vector (see
  [Plot summaries](#plot-summaries)).
- `transcript`: the vector of what an edition's stored transcript says,
  keyed by the edition's id, and `section`: the vector of one two-minute
  window of it, keyed by `<edition id>:<write id>:<start in milliseconds>`. The
  `transcribe` job writes both (see
  [Vectors of a transcript](../server/media.md#vectors-of-a-transcript)).
  The Library's search reads the first
  ([Library search](library-search.md#meaning)); no ranking reads either.

The text of a work and of a candidate is built the same way (text
format 4): title, genres and the whole description, with its markup
removed first (tags dropped, common entities decoded). A model reads at
most 512 tokens of a text, so a description longer than 1,600
characters is cut at sentence ends into pieces of at most 1,600
characters, each embedded after the title and genre line; the book's
text vector is the pieces' vectors added at length 1 each and made
length 1. A description is embedded in at most 16 pieces (25,600
characters), which bounds what one malformed record costs; store
synopses run to a few thousand characters. Format 3 kept only the first
1,200 characters, which left the end of a long synopsis out (see
[Whole descriptions](taste-evaluation.md#whole-descriptions)). Authors and series
are left out of a book that has genres or a description: the ranking
already adds points for a liked author on its own, and a name in the
vector counted the author a second time. Measured on two models, taking
names out cost no quality and put fewer of the ten best by authors the
taste already has (see
[Names and kinds of book](taste-evaluation.md#names-and-kinds-of-book)).
A book with neither keeps its authors and series, the only text it has
beside the title. Narrators are always left out: a narrator reads books
of every kind.

A book with genres gets its vector from two texts. The model reads a
synopsis for what happens in it and tells kinds of book apart poorly:
with the default model, of thirty books with real store records (five
kinds: science fiction, fantasy, literary and historical fiction,
mysteries, nonfiction), 21 sat nearest the other books of their own
kind. So the genre line is also embedded alone, and the book's vector is
the text's and the genre line's added together, each at length 1, and
made length 1 again. The same thirty books then sit 29 nearest their own
kind, and a search by meaning still finds each book by what its synopsis
says. Leaving marketing lines out of the synopsis, repeating the genre
line in the text and cutting the synopsis shorter were each tried and
changed little (21 to 26 of 30). A genre line that many books share is
embedded once per batch. A book with no genres has its text's vector
alone.

| Vector of a book | Nearest their own kind, of 30 |
| --- | --- |
| Text alone | 21 |
| Text, marketing lines left out | 21 |
| Text with the genre line twice | 26 |
| Text and genre line, genre at half weight | 28 |
| Text and genre line, equal weight (used) | 29 |
| Text and genre line, genre at double weight | 29 |

At double weight a store's first label decides too much: a space novel
that a store files under thrillers first joins the thrillers.

A work that only a wish names carries a title and an author and nothing
else, which would group wishes by the words of their titles. Such a
work is embedded with the series, genres and description its open wish
holds from the store it was made at, each used only where the work has
none of its own. A wishlist entry is ranked from the same fields. When a
wish learns more of its book, the next embedding pass sees another text
and embeds the work again.

A work the catalog adds from a store's series or author shelf is kept
the same way, with a title and credits, while the store listing it came
from has the whole synopsis. When neither the work nor a wish for it has
a description, the first synopsis among the work's pooled listings (in
listing id order) is used, with those listings' categories and series
where the work and its wish name none. Without it such a book is placed
from its title alone, far from books of its kind. The taste's naming and
the radar read the same filled text, so such a book is named, given its
genres and placed as it was embedded.

### Which space serves

A space **covers** the library when it holds a vector for every work. A
ranking reads the first of:

1. this node's model, when its space covers the library;
2. another model's space that covers it (the newest): the model the
   library used before a change, or the one another node embeds with;
3. the stand-in.

So a model that was just installed, changed to another model or updated
to a new revision does not serve at once. The vectors the library had
keep serving until the new model has embedded every work, and no ranking
ever mixes the two.

The rule is worked out from the table on every ranking; nothing records
which space is "current". A node without the model plugin ranks on the
vectors another node stored. It cannot embed new candidates in that
space, so those rank without a similarity score until a node with the
model ranks them.

### Embedding the library

The stand-in's work vectors cost next to nothing, so the ranking job
makes them itself while the stand-in serves.

A candidate fetch writes the stores' listings as works, each without a
vector, which costs a model's space its cover. So a ranking on a node
whose model has embedded the library before embeds the new works itself
first, for at most 10 seconds, and then reads the model's space as
before. Without this the ranking after every fetch would score with the
stand-in and store a taste with no profile. When 10 seconds do not embed
them all (a busy database, a large fetch), the `discover_embed` job is
queued for the rest and the ranking still reads the node's model's space
as long as it holds a vector for at least 9 in 10 works; the works
without one score no similarity. A library the model has not embedded
that far is left to the job, and the stand-in serves meanwhile.

When the model already holds vectors for part of the library, at most
256 works lack one, and those are too many for the model's space to serve
(it holds a vector for fewer than 9 in 10 works), the ranking job does
not rank on the stand-in at all: it queues the `discover_embed` job and
leaves the stored shelves as they are (a page with none keeps its
placeholders). The embedding job ranks every stored feed again when it
ends, and also every person whose stores were asked but who has no shelves
yet, since their first ranking is one that waited. They go first; when
the job queue is full, those left out are ranked when their page is next
read. Ranking on the stand-in there gave
poor shelves for a minute that then reshuffled; the hosted demo's first
shelves did both, since a session's first fetch adds store works the
baked vectors do not cover.

The ranking reads the model's space at once, with no wait, when it holds
a vector for at least 9 in 10 works. It ranks on the stand-in as before
when the model holds no vector yet, when more than 256 works lack one,
and for an hour after an embedding turn on the node failed; a failed
turn also ranks them all again, so no shelves wait on a job
that ended.

A candidate fetch itself embeds nothing. It builds the taste's profile
from the stored vectors of the space that serves (or of a model's space
holding at least 9 in 10 works), so the profile people
are shown stays in place through a fetch and the stores are asked by the
taste's interests.

A model's work vectors are made by a `discover_embed` job, pinned to the
node whose plugin serves the model. It is queued when:

- the daemon starts, or a model is installed on the node (the model
  router reports a change). When every work already has a vector of the
  model, the job could only find works that changed while the daemon was
  away, and it reads the whole library to do so. It is then queued ten
  minutes later, so it does not slow the first pages after a start;
- a ranking finds that the node's model does not serve yet;
- a ranking runs and the node has not looked for changed works for an
  hour;
- a catalog fill pools new store works. Without this, a large fill (for
  example the first fill after a big library scan) left so many works
  without a vector that the model no longer covered nearly all of them,
  and the radar and search by meaning answered `embedding` until the
  next hourly look or restart. A node without a model queues the job
  for every other live node, as the one that serves the model may not be
  the one that filled; a node with no model ends it at once.
  When the job is already queued, running or parked, the fill asks it to
  walk every work once more when it ends: it goes on from the last work
  it read, by id, and would pass over new works behind it. A fill while
  the job ranks and prunes at its end, and the daemon's start with a job
  parked from before, ask the same, so the job walks again before it
  ends. Whatever asked, a job that ends with works still lacking a vector
  of its model walks once more from the first work, since a fill on
  another node or before a restart can leave works behind its cursor
  with nothing in this daemon's memory to say so.

The job walks `works` in id order, 128 at a time. Each page costs one
read of the works, one read of their stored text hashes, and model runs
of 16 texts for the works whose vector is missing or whose text changed.
It embeds in 10-second slices under the Discover gate, so a ranking
waits one slice at most, and it stops between slices when cancelled.
Each slice reads at least one page, including the open wishes for those
works. After each unfinished slice the job saves the last completed work
ID, model and revision, and number of vectors written. A replacement
worker resumes there after a restart. Orphan vectors are pruned once at
the start of a sweep. The checkpoint also records which model served at
the start, so intermediate claims do not recalculate whole-library
vector coverage.

A first embedding of a large library takes many minutes, and a node runs
one job at a time by default. So after 60 seconds the job looks whether
another job waits. If one does, it parks itself (`pending`, with the
model and the last work looked at as its checkpoint) for 2 seconds, the
worker takes the waiting job, and the embedding goes on from its
checkpoint when it is claimed again. A checkpoint of another model or
revision is ignored and the walk starts over.
Vectors written before a failure stay, and the next job continues from
them. If the model changes revision while the job runs, the job fails
and the next one starts on the new revision.

When the job changed what rankings read, it queues a `discover_feed` job
for every subject with a stored feed.

Candidate texts with no stored vector are embedded inside the ranking,
for up to 45 seconds a ranking; the rest rank without similarity and are
embedded by a later ranking.

The CLI runs no model plugin: `bookclerk discover embed` and
`bookclerk discover recommend` make and rank on the stand-in's vectors.

### Plot summaries

A store's blurb sells a book, and blurbs of one kind of book read alike.
A plot summary says what happens in it. When a metadata provider answers
`MetadataProvider.passages` (see
[Metadata providers](../plugins/abi.md#metadata-providers)), such as the
optional `wikipedia` plugin, each work's summary is embedded and folded
into the work's vector:

1. A sweep every 30 minutes, on each node that serves a text embedding
   model, admits a `passage_lookup` job pinned to that node when a
   metadata provider is deployed and a work is due. The stand-in embeds
   no summaries.
2. A work is due when it has no row in `work_passages`, when its answer
   is 30 days old, when its last failure's backoff has passed (5 minutes,
   doubling per failure, up to a day), or when its summary was embedded
   with another model or revision than the node's.
3. Each batch takes 8 due works in id order. A work is asked about by its
   editions' identifiers and its own Open Library work id (at most 64),
   never by its title, in its expressions' languages, then the model's
   languages, then English (at most 8). A work with no identifier is
   recorded as having no summary.
4. Of the passages answered, the first in the most preferred language is
   embedded with the work's title, in pieces like a description. The
   vector is stored as the work's `narrative` row. `work_passages` keeps
   the text with the provider, language, revision, page address, licence
   and page title, which its licence asks to be shown beside it.
5. A clean answer with no passage removes the work's `narrative` rows.
   A failed answer keeps a summary already found with the same model.
6. A job runs at most 15 batches, 2 seconds apart, and stops early when
   a whole batch fails. A provider that asks to be called less often ends
   the batch at that work: the works it did not answer stay due, no further
   batch runs, and the provider registry keeps the provider paused for its
   wait, so a later sweep asks nothing of it until then. When it found or
   dropped a summary, it admits the node's `discover_embed`.

The embedding job then folds each work's narrative vector into its
vector: the work's text vector and the narrative vector, each at length
1, the narrative at half weight, added and made length 1. A work whose
summary changed, appeared or went away has another stamp, so it is
embedded again. The half weight is a first choice, not yet measured on
the [taste evaluation](taste-evaluation.md).

### Removing vectors

- A work's vectors, its narrative vector included, and its
  `work_passages` row go when the work goes.
- A `text` vector no ranking has read for 14 days is removed.
- Once a model's space serves, vectors of every other space that were
  not written for a day are removed. That includes the stand-in's, and
  the previous model's after a change. While the stand-in serves,
  nothing of another space is removed: a model part-way through
  embedding keeps its progress.

### Scoring similarity

How a candidate's similarity counts depends on the vectors and on whether
the reader's taste has [axes](#taste-axes).

- **Stand-in**: the cosine between the candidate and the centroid of the
  reader's seed works. Above 0.15 it adds `cosine × 12` points.
- **Model, taste with axes**: the candidate is measured against every
  axis of the reader's [taste profile](#the-taste-profile). Its fit on
  an axis runs from 0 (no closer to the axis than books that have
  nothing to do with it) to 1 (as close as the axis's own works sit to
  it), times the axis's pull (half, and half of its strength). The fit is a property of the
  book and the profile: it does not change with the other candidates of
  the ranking. The book scores as its best axis. A score above 0.25 adds
  `score × 6` points, so a book at a full fit on the strongest axis gets
  6 points, and a book between two interests gets no more than a book in
  the middle of one. Adding the fits up (the best in full, the second at
  half, the third at a quarter) was measured and put fewer books of a
  person's smaller interest on the first row; see
  [Taste evaluation](taste-evaluation.md) and
  [the scale of an axis](#the-scale-of-an-axis).
- **Model, taste without axes**: no similarity points. A taste has no
  axis in a model's space when it has no seed work with a vector, one,
  or a few that are not alike enough to be an interest. A model's
  cosines sit in a narrow, high band that differs from model to model
  (unrelated books often score above 0.5), so a cosine to one book or to
  a centroid means nothing without a scale, and such a taste has no works
  to take one from. No evidence means general discovery. One known book
  still counts: its author, narrator, series and genres score as always,
  and it is one of the books the stores are asked about, which is where
  books like it come from. Similarity is measured from the first axis
  on, which takes two works that share an interest. Candidate texts are
  embedded all the same, so that ranking has their vectors.

> [!NOTE]
> Until this was so, a taste without axes was judged against the other
> candidates of the same ranking (points for standing above their mean),
> and only in a ranking of 12 texts or more. The same book then scored
> differently beside different candidates, and a ranking of 11 differed
> from one of 12. No score now depends on what else is ranked.

> [!NOTE]
> The weights are a first setting, chosen so that similarity counts for
> about as much as it did with the stand-in. They are tested on small
> built libraries, not measured on real ones.

### Taste axes

One average of everything a person likes sits between their tastes and
is close to none of them: the mean of hard science fiction and cosy
mysteries is neither. With a model's vectors, a taste is therefore split
into axes when it is stored (`crates/bookclerk-discover/src/taste_axes.rs`),
and the axes are kept as the person's [taste profile](#the-taste-profile).
The stand-in's hash vectors do not group by meaning and get none.

**Seeds.** The seed works are the taste's books and open wishes, each
with a weight:

| Signal | Weight |
| --- | --- |
| Finished | 3 |
| Rated four stars or more (three) | 2 (1) |
| In the library (an account or a branch holds it, with its audio or not), or held on the patron's linked accounts in another of their libraries ([person records](../adr/person-state.md)) | 0.5 |
| Listening | The listen's engagement, up to 6 |
| Open wish | 1.5, or the book's own weight when that is more |

The weights add up: a finished book in the library counts 3.5.

**The newest signals count most.** When the profile is built, each seed
weight is multiplied by `1 / log2(2 + n)`, where `n` is the number of
seed works with a newer signal (`recency` in `taste_interests.rs`). A
work's signal is its newest purchase (of any of its listings), listen
or open wish (`profile_seeds` in `precompute.rs`); a patron's books are
dated by purchases on their own linked accounts and their wishes by
their own wishing alone, so another patron's newer purchase of the same
work does not make it recent for them. The household's books, and the
operator's taste, keep everyone's dates. Works of one moment share a place, and
works with no date share the oldest. The newest work counts in full,
the third newest half, and one a thousand signals back about a tenth.
There is no fixed window of "recent": a person who reads a book a year
and one who reads a book a day both have their newest books count most.

**New is when a work first showed up.** Each seed also has a first age:
the number of seed works whose oldest purchase, listen or wish is newer
than its own. New interests and the **New** mark read the first age, so
listening to an old book again makes it count more without making it
new.

A work's listening counts once. When several listening rows are about
the same work (the same listen reported by two integrations, or two
editions of the work), the row with the most engagement counts and the
others add nothing, to the seed weight and to the liked authors alike.
A row is a position in a book, not a count of listens, so listening to
a finished book again adds nothing either.

**A book rated low is no seed.** A book the person rated under three
stars is taken out of the taste before anything is counted
(`drop_disliked` in `precompute.rs`), with its listening: holding it,
finishing it and the hours spent on it stop counting as liking it. It
seeds no axis and no store query and adds nothing to a liked author,
narrator or series. It is not held against anything either: one disliked
book says nothing of its genre, so nothing is subtracted. It still counts
as held, and as something known of the person.

**One decision for every use of a wish.** A wish reaches a taste three
ways: its work as a seed of the profile, its title as a seed asked of
the stores, and its title as the name of a wish shelf. All three go
through one check (`wish_shapes_taste` in `precompute.rs`). A wish does
not shape the taste when its work is one the person left out of their
taste, one their scope hides, or one they rated under three stars
themselves: what they said of the book outright counts over having
wished for it once. Wishes differ from books in one way on purpose:
another person's low rating does not undo a wish, since a household
rating is a mean of others' opinions and the wish is the person's own.
The wish itself is never touched. It stays on the wishlist and in the
request queue, with its owners and its listening. A wish whose work is
not known yet has nothing said of it and counts.

A household book blended into a member's taste counts at half or less,
as it does everywhere. So a wish outweighs a book that is only in the house
library and weighs less than a book the person finished or rated well.
A patron's taste takes their own wishes alone, also while the library's
books stand in for theirs; only the operator's taste, which is the
library's, takes everyone's.

**What a patron may not see is no seed.** A work the patron's scope
hides (`work_scope_for_subject`, `works_hidden_by`) is taken out of the
books a taste is loaded from, with its listening, before anything is
counted, on every path: their own books, the library's books that blend
in and the library's taste as a whole. A hidden work so shapes no
centroid, name, count or score. The scope is read against the library's
page index; until that is built a scoped patron's taste has no library
books (nothing is assumed visible), and a scope that cannot be read
builds no taste. The operator has no scope. A work nobody holds has no
row for a scope to judge, so a patron's own wish for one still counts.
A wish for a held work their scope hides does not, nor does a wish
that names such a book by ASIN or ISBN.

**Grouping.** Every seed work with a vector is grouped, up to the 10,000
heaviest, with nothing left to chance, so the same taste gives the same
axes (`crates/bookclerk-discover/src/taste_interests.rs`). A taste is
split into fine interests, up to 30, and a ranking, a search and
[My Taste](#my-taste) read every one of them. They are also joined into
three to six broad groups, which the [radar](#the-taste-radar) uses to
share its taste spokes out by weight; each spoke it draws is still one
interest, or one of the book's own genres.

1. **The first build** starts from a merge step on at most 400 works
   picked for coverage: the heaviest half of them, then each time the
   work least like any picked so far. Starting from every work on its
   own, the two most alike groups are joined again and again. Two
   groups are as alike as their works are on average. This gives one
   way to split the works into each number of groups.
2. **Each split is settled** over every seed work by spherical k-means:
   every work moves to the group whose centre it is most like, until
   none moves (at most 25 rounds). A group of fewer than 2 works is
   dissolved into the others.
3. **The split that holds together best is kept.** A larger taste keeps
   a split with more groups instead, up to one group per 8 works, the
   most groups that still hold at least 80% as well as the best. A split
   holds together when its works sit closer to the works of their own
   group than to those of the nearest other group (the mean silhouette).
4. **Every later build** starts from where the stored interests point,
   so an interest stays put while its works do. A first build is made
   beside it, and replaces it only when it holds together 1.2 times as
   well.
5. **New interests** are looked for among the newest works: those that
   weigh at least 1.5 times the median by the recency of when they first
   showed up. One that no interest
   holds is loose. A work is held when it is at least as alike to some
   interest's centre (taken without the newest works) as the interests'
   own works are to theirs, but for the least alike 1 in 20. Starting
   from the newest loose work, the loose works alike to it are gathered.
   A gathering becomes an interest of its own when it has at least 2
   works, sits at least 0.8 times as tightly as the median interest, and
   its middle is loose too. An interest left with fewer than 2 works
   after its newest works moved out has them join the interest they are
   most like, so an older work does not drop out of the taste. When that
   leaves more than 30 interests, the
   two most alike are joined until it fits. A later build starts from
   the new interest like any other, so it stays.
6. **Broad groups.** A taste of more than six interests has them joined
   into three to six broad groups by the merge step on where they point.
   In each split, a group holding less than one in twenty of the taste's
   weight joins the group its interests are most like on average, so a
   handful of books far from everything else (a few politics books in a
   library of fiction) does not take a spoke of its own while every other
   interest shares one. The split kept is the one of at least three groups
   that holds together best, with an interest alone in its group counting
   0; when no split keeps three groups of that weight, the splits are
   compared unjoined. A taste of six interests or fewer is not joined:
   each interest is a group of its own.

The number of interests so follows from the books and grows with them. A
small taste with one clear leaning has two, the leaning and the rest,
and not three made up to fill a chart. A library of a thousand books
shows its sub-genres, such as vampires beside werewolves, as interests of
their own under one broad group.

Works are grouped by meaning alone. A model's vectors all point roughly
the same way, which hides what tells one theme from another, so the
plain mean of the seed works' vectors is taken out of each before they
are grouped. A work's weight does not decide which group it joins: it
decides where the axis then points and how much the axis counts. A few
heavy wishes therefore do not pull unlike wishes into one group.

A work nothing is known of (no genre, series or description) is embedded
from its title and author alone. Such works sit together whatever they
are about, so they are left out of the grouping while the works
something is known of are at least half of the taste. They stay seeds of
the taste's one centroid.

| Rule | Value |
| --- | --- |
| Seed works grouped | Every one with a vector, up to the 10,000 heaviest; the merge step of a first build reads at most 400 |
| Fine interests | Up to 30, and up to one per 8 works; the most holding at least 80% as well as the best split |
| Works that do not split (best score under 0.05), or fewer than 4 works | One interest |
| Works an interest needs | 2; a smaller group is dissolved into the others |
| A later build | Starts from the stored interests; a fresh split replaces them only when it holds 1.2 times as well |
| Recency weight | `1 / log2(2 + n)`, `n` the seed works with a newer signal |
| New interests | Among works weighing 1.5 times the median by the recency of when they first showed up; held at the 1-in-20 bar; at least 2 works, 0.8 times the median tightness; at 30, the two most alike interests join |
| New badge | Every work of the interest first showed up among the newest 20, at least 20 other works arrived before them, and fewer than half of its works were already in the profile before, outside its new interests |
| Broad groups | 3 to 6 over more than 6 interests; otherwise each interest is its own |
| Fewer than 2 seed works with a vector | No axes; a model's ranking gives no similarity points |
| Order | The interest (and the broad group) with the most weight first |

Measured on both models with 7,269 Open Library works in 20 close
sub-genres ([taste evaluation](taste-evaluation.md)), this grouping kept
the same interests every time when every vector was moved by about 0.01
in cosine, against 82% to 85% for the six-axis merge used before. At
5,000 seed works it ranked as well as that one at 400 (NDCG 1.000), and
it found a small interest 83% to 87% of the time against 59% to 65%.
With recency weights, a new kind of book added as the newest works was
found as an interest of its own 92% to 100% of the time, on three test
sets and both models, against 14% to 62% without the finder. On the
sub-genre set, 8% to 12% of builds also made an interest of the newest
works when nothing new had come in; on the others, 0% to 5%.

What the groups are depends on what the vectors tell apart. With a
book's text alone, a member with 22 books and four wishes got a fantasy
group, a science fiction group that held a history of humankind, and
one group of everything else, novels, mysteries and memoirs alike,
named after the two wishes in it. With the genre line in each vector
([Vector spaces](#vector-spaces)) the same taste is five groups:
literary and historical fiction, mysteries, nonfiction, space novels,
and fantasy.

A taste can so have one or two axes. They rank the same way; the
[radar](#the-taste-radar) shows them as rows, since it takes three to
make a shape.

**Names.** An axis is named by what its works share and the person's
other works lack, whatever genre a store files them under. A name is a
genre label, a series, or a phrase of two to four words from the works'
descriptions (as much as is embedded, markup removed, with no
common word or number in it), such as "generation ship". Its distinctiveness is the share of the axis's works that
carry it less the share of the other axes' works that do, each work
counted by its weight: the wishes that make an axis name it, not the
light library books that sit with them. A work only a wish names is
read with the genres, series and description its wish holds.

| Rule | Value |
| --- | --- |
| Works that must carry a genre or series | 2, and a third of the axis's weight |
| Works that must carry a phrase | 2, and half of the axis's weight |
| Least distinctiveness | 0.2 |
| Phrase against genre or series | The phrase must be 0.15 more distinctive |
| Works that count | Only works that carry a name of that kind at all: a work with no genre or series has no say in a genre, one with no description none in a phrase. They must make up half of the axis's weight for that kind of name to be used |
| Names within 0.05 of the most distinctive | The one with more words, then the more distinctive, then by name |
| Genre labels | The parts of a work's genre line, split on `;` or `>` when it has either (so "Mystery, Thriller & Suspense" stays one label), else on commas; broad labels such as "Fiction" and catch-alls such as "Literary Fiction" and "Genre Fiction" are left out |
| A narrower genre | A genre that qualifies, and that the person's other works carry at least as much as the axis's do, gives way to a narrower one under it in a store's ladder (`A > B`) that qualifies too and carries at least two thirds of its weight, counting only its works that carry the narrower one under it: an axis of technothrillers is "Technothrillers", not the "Thriller & Suspense" every thriller is filed under |
| Nothing qualifies | "Like" and the title of the work nearest the axis's centroid |

No two axes of a taste share a name.

**Mixed axes.** An axis of at least 12 works named by a broad rung of
a store's ladder, the top one or the one just under it in at least
half of the ladders that name it ("Mystery, Thriller & Suspense",
"Thriller & Suspense", "Science Fiction"; one store filing it deeper
does not make it narrow), holds
several kinds the store shelves together, such as military thrillers,
detective mysteries and westerns, none of which covers enough of it to
name it. Such an axis is split in two by meaning (k-means from its
heaviest work and the work least like it, with what its works share
taken out), and the split is kept when each half has at least 5 works
and both are named, beside the other axes, by a genre or series other
than each other's and a work's title. One half may keep the old name:
a "Thriller & Suspense" of spy thrillers and detective mysteries keeps
the spy thrillers and names the rest "Mystery". A split refused is
logged at debug level with why. One split per axis and build, and none
that would take the taste past 30 axes; the axes are then ordered by
weight again, heaviest first. A half that kept the broad name may be
split again by a later build, which starts from it, only while it is
still large and mixed enough, so the splitting stops.

A phrase or genre label written all in lower case or all in capitals is
shown in title case, like the labels beside it ("science fiction" becomes
"Science Fiction", "GENERATION SHIP" becomes "Generation Ship"). One that
already has a capital of its own ("FBI agent") is shown as written.
A phrase made only of praise or of a reviewer's name ("Best Books",
"Library Journal", "Starred Review") names no axis: it says how the books
were received, not what they are about. Nor does a phrase that says how
a book sold or what it won ("New York Times bestseller", "million copies
sold", "National Book Award"): unrelated books carry the same claim.

### The taste profile

The axes of a taste are stored as one profile
(`crates/bookclerk-discover/src/taste_profile.rs`). Discover's ranking,
the [store search](#ordering-a-page-with-its-meaning) and the
[radar](#the-taste-radar) all read that profile and score a book with
the same function, so one book has one fit for one revision of the
profile, wherever it is shown and whatever else is shown beside it.

**What a profile holds.**

| Part | Meaning |
| --- | --- |
| `revision` | The first 16 hex digits of the SHA-256 of the profile's content. A profile that was cut or changed after it was written does not read |
| `space` | The model, its revision and language packs, and the format of the text books are embedded from. Vectors are only compared within one space |
| `calibration_version` | The rules the scales were measured by. A profile of another version is built again |
| `reference` | Absent on every install. The evaluation harness names a background it measured against here |
| `axes` | Each fine interest: an id, its name, its works with their weight and evidence, where it points, its scale and its strength |
| `groups` | The broad groups the radar draws, when there are more than six axes: an id (`gr_` and ten hex digits of the id of its heaviest axis), a name and its axes, heaviest first. Absent otherwise, and on a profile built before groups existed |
| `unplaced` | Seed works with a vector that are on no axis |
| `seeds` | How many seed works were wanted and how many had a vector |

An axis's id is `ax_` and ten hex digits, taken from the work nearest
the centre of the axis when it first appears. When a profile is built
again, an axis that continues an axis of the stored profile keeps that
axis's id, so what a person set for an axis stays with it as their
library grows ([kept choices](#my-taste) has the rule).

**Where an axis points** is stored: the weighted mean of its works' unit
vectors when the profile was built. A reader of the profile does not
compute it again from whatever vectors it has at hand.

#### The scale of an axis

Nearly every book sits within a narrow band of cosines to any centre,
so a cosine says little by itself. Each axis carries its own scale, and
a book's fit is where it lands on it.

| End | Value |
| --- | --- |
| A fit of 1 | The weighted mean cosine of the axis's own works to the axis, each counted in where the axis points |
| A fit of 0 | The cosine that 90% of the works on the taste's other axes stay under, and at most 0.20 below halfway between a fit of 1 and where a further book of the kind is expected (`own_expected`). The works of a sibling axis, one whose centre sits at least as close as `own_expected`, are left out. For a taste's only axis, or one whose other axes are all siblings, that bound |
| Narrowest scale | 0.02 |

A work is part of where its axis points, so the upper end is a high bar
for an axis of few works: with two works each is half of what it is
measured against, and no other book reaches that. That is intended. A
few works say little about an interest, and a bar set where a further
book of their kind would sit (each work measured with itself taken out
first) made much of the catalog a full fit on small axes and ranked
worse ([Taste evaluation](taste-evaluation.md)). As an axis gains works
the two bars meet. The profile records both, and the cosine a further
book of the kind can be expected to reach (`own_inside`, `own_held_out`
and `own_expected` in an axis's `calibration`).

A low fit says little similarity was found. It does not say the person
would dislike the book.

**A scale comes from the taste's own works.** The lower end is set by
books the person is known to like for another reason: the works on
their other axes, but not their sibling axes: fine interests split one
kind of book into several, and an axis that ended where its siblings'
works sit read books of its own kind as unrelated
([Where a scale ends](taste-evaluation.md#where-a-scale-ends)). Nothing
else is read, so a scale does not move with
the stores a person has, the candidates fetched for them or the order
they came in, and building a profile calls no model. The 0.20 limit
keeps interests that are far apart from making every book between them
a part fit.

An earlier version measured against 192 invented book texts that every
install embedded. Ranking is as good without them
([Scales without a background](taste-evaluation.md#scales-without-a-background)),
so installs no longer embed or store them. What changed for a reader:

- Fewer books pass the 0.25 that reads as "similar", and fewer of them
  are of another kind.
- The limit is a number in cosines, so it suits some models better than
  others. It was measured on two.
- Every group of seed works is an axis. Seed works in no group go to
  `unplaced` and score nothing on an axis; a profile with no axis gets
  no similarity points from a model's vectors.

**Strength.** An axis also has a strength, used when ranking: the square
root of its works' mean weight over that of the taste's heaviest axis.
An axis of wishes (1.5 each) has strength 1 beside an axis of books that
are only in the house library (0.25 each), which has 0.41. The radar
shows the fit without the strength.

A ranking multiplies a fit by the axis's **pull**: half, and half of the
strength, so 0.5 to 1. The strength alone let three wishes take a whole
shelf from ten library books; with no strength a wish counted no more
than a held book ([Taste evaluation](taste-evaluation.md)).

**Share.** How much of the taste an axis carries is its share
(`SemanticProfile::axis_shares`): the square root of its weight (all its
works' weights together, `ProfileAxis::mass`) over the heaviest axis's,
so 1 for the heaviest. A broad group's share is of its interests'
weights together (`SemanticProfile::group_shares`). Unlike the strength,
which is an average, the share grows with an axis's works: nine wished
books do not outweigh two hundred on the shelves. The radar and My Taste
show the share. A ranking uses the weight behind it to share out a row, not
to score a book: the first 20 places of the "Similar to your books and
wishes" shelf and of each store's shelf go to the interests in proportion to
their weights, times what the person asked of them (`varied_order`). An
interest takes part while its best title left fits at least 75% as well as
the best title left, before the pull. Titles that the series and author caps
leave out take none of the places, and the titles that open the row because
no earlier row does count for their interests. Multiplying scores by the share was
measured and left a row with one interest
([Taste evaluation](taste-evaluation.md#sharing-a-row)).

An axis also reports its **support** (how many works are on it) and a
**confidence**, `n / (n + 2)` for `n` works counted by their weights:
0.5 for two works, 0.8 for eight. Confidence is told to the reader and
does not rank: lowering the fit of axes with few works was measured and
ranked no better.

**Works between two interests.** A work is on one axis, the one it is
nearest, and counts toward where that axis points only. When it also
fits another axis at 0.4 or more it is recorded as near that one too
(`also` on the work), so a reader can show it under both. With few
works of a kind this is common: a member with three hard science
fiction novels and five epic fantasies has Dune on the fantasy axis and
near the science fiction one.

**A taste's own works.** A library work that is on an axis is measured
against that axis without itself, so its fit says how well it goes with
the person's other works there.
The work is recognised by its work id, whichever edition or listing
it is reached through. Each work on a profile records a stamp of the
vector it was built with (`built_with`), and its share is taken out of
the axis only when the vector being measured has that stamp. A caller
that holds the vector in another form names the stored vector's stamp
(`fit_known_stamped`): the radar's index keeps every vector at unit
length, which stamps differently.

A work on an axis that was embedded again since the build has **no fit**
until the profile is built again (`FitUnavailable::KnownWorkChanged`).
The axis still points where the earlier vector put it. Held out, the
new vector would be subtracted from an axis it was never part of;
measured as a stranger, the work would be compared with an axis its own
earlier vector is still in, which reads as a closer fit than it has.
The radar answers `rebuilding` for that work and queues the taste to be
built again; other works are placed as before. A work the profile left
unplaced is on no axis and is measured as any book. A profile stored
before works recorded their stamp cannot tell, and holds the work out.

The ranking does the same for a wished title. A candidate card or a
wishlist entry whose work is on an axis is measured by that work's
stored vector, without itself, so it gets the fit the radar shows for
the work (`TasteSimilarity` in `crates/bookclerk-discover/src/recommend.rs`).
Any other card is measured by its store text. So is a work on an axis
that has no stored vector yet. A work embedded again since the build
has no fit, and gets no similarity boost until the profile is built
again.

**Evidence.** Each work on a profile records why it is there: the person
finished it, rated it three stars or more, listened to some of it, holds
it on an account of theirs, or wished for it. A work blended in from the
household while the person has few books of their own is marked
`household` and nothing else, so it is never presented as the person's
own.

#### Storage

The profile is not part of the taste cell and is never cut to fit one.
Each store of a taste writes a whole new, immutable *generation*, and
`discover_tastes` is only a pointer naming the subject's active one:

| Table | Holds |
| --- | --- |
| `discover_tastes` | The pointer: the active generation's id and a `revision` that grows by one with each activation |
| `discover_taste_generations` | One row per write: the taste cell, the profile when it fits one piece, its piece count otherwise, the builder's input digest, the generation it was staged to replace, when it started and when it was retired |
| `discover_taste_parts` | The pieces of a profile too wide for one statement or cell (small adapters), under their generation |

A store goes through
`LibraryStore::publish_discover_taste` in four steps:

1. **Stage.** The generation's row is written, then every piece. Each
   piece goes in only while its row is live. Readers do not see any of
   it yet.
2. **Check the inputs.** The [input revisions](#input-revisions) are
   read. When they are the ones the builder read before it read its
   inputs, nothing it read can have changed and nothing is read again.
   Otherwise the builder is asked for the digest of its inputs as they
   are now; when that differs from the digest it built from (a patron
   left a work out, a vector changed), nothing is published and the
   answer is `InputsChanged`.
3. **Activate.** One atomic SQL-v1 batch moves the pointer to the new
   generation, only while the pointer still names the generation the
   builder started from, the new one is live with all its pieces, and
   the three decision revisions still read as step 2 read them. That
   last condition is part of the statement that moves the pointer, so a
   choice, a rating or a visibility change that lands after step 2 and
   before the pointer moves keeps the generation from becoming active.
   Step 2 is then made again, three times at most. The same batch
   records the revisions on the generation and marks the replaced one
   retired. A builder that lost to another writer is answered
   `Superseded`, and its generation is withdrawn.
4. **Sweep.** Generations of that subject that were retired at least
   10 minutes ago, or staged at least an hour ago and never activated,
   are deleted. The active generation is never deleted, whatever its age.

The digest is a SHA-256 over everything a build reads
(`taste_inputs` in `precompute.rs`):

- the ranking policy version (`RANKING_POLICY_VERSION`: how evidence
  becomes seed weights, what a candidate's genres add and the reader's
  languages), the scale version, the embedding text format and the stored
  taste format;
- the subject and whether the taste is their own or the library's;
- every seed work with its weight and the evidence behind it, so a rating,
  a finish, a work left out or a work a scope now hides changes it;
- the stored taste as it would be written, whole: the liked authors,
  narrators, categories and series with their weights, and the context
  the shelf titles are made from;
- the wishes, the titles and identifiers asked of the stores for them,
  and the linked store accounts;
- the vector space, and the stamp of each seed work's stored vector, so a
  work embedded again from changed text changes it;
- what an axis is named from: each seed work's title, series, genres
  and description.

The builder computes it from the inputs it captured, in a canonical
form (object keys in order), and again at step 2 only when a revision
moved. A build that was withdrawn is made again from a fresh read, up
to three times in one store; after that the ranking fails and the next
one builds the taste again.

#### Input revisions

A clock cannot say whether a taste is older than a change, and a digest
can only be compared by reading everything again. So each kind of input
has a counter that a write to it moves forward by one, in
`discover_input_revisions`. Nothing here is held in a process: every node
reads and moves the same rows.

| Revision | Moves with | Checked |
| --- | --- | --- |
| The subject's (`user:7`) | A work left out or taken back, the library setting, an axis renamed or weighed, the choices reset or forgotten, another preferred language | In the activating statement, when a feed is stored, and on each read |
| `*scope` | A patron's visibility rules, a membership or a role change | The same |
| `*evidence` | A finish (marked by hand or by the player reaching the end), a rating, a tag, a wish, a change to the series, genres or synopsis a store gave for a wish, listening, a store account linked or unlinked | The same |
| `*held` | A held work's title record added, removed or changed ([the held works' titles](#the-held-works-titles)); a refresh that finds the same checksum moves nothing | By readers of the taste |
| `*catalog` | A work vector stored or made again, an edition's metadata filled in | By readers of the taste |

The same table holds `*transcripts`, which moves when the vector of a book's
transcript is stored or made again. No taste reads those vectors. It tells the
[Library's search](library-search.md) on every node to read them again,
whatever the clock of the node that wrote them says.

A builder reads the five before it reads anything else, so whatever it
then reads is at least that new. The generation records the five it was
activated at (`input_fence`), and a ranking takes a stored taste as
fresh only when they are the five as they are now.

The first three are **decisions**: someone said something, and no taste
or feed from before it may be published after it. They are checked in
the statement that publishes. The last two are the **catalog**: a scan
or an embedding pass moves them many times a second, and a build that
had to outrun them would never publish. `*held` does not follow the
`library` live topic, which every page index write moves: it moves only
for what a taste reads of a held work, so a scan that changes nothing of
that leaves stored tastes fresh. While the rows behind it have no
finished build, the `library` live topic is read in its place (recorded
as a negative number, so the two are never taken for each other). They are compared by readers
instead: a taste activated before the catalog moved is built again by
the next ranking, and its digest is compared again at step 2.

> [!NOTE]
> A write made as one batch moves its revision in that batch: taste
> choices, a preferred language, a person's state on a book, a finish the
> player reports, a store account's sign-in and a patron scope. A write that is a single
> statement on the store connection or a named operation (a listening
> batch, a wish and its store details, an account link, a role change,
> a work vector, a metadata fill) moves it right after it commits. A build
> between the two can publish a taste from before the write; the revision then marks
> it as such and the next ranking builds it again. A scan's own writes
> move the `library` revision when its job ends.

An authorization change fails closed at each step: a build that began
before a scope changed cannot activate, a ranking that began before it
cannot store its feed, and a feed or profile stored before it is not
shown ([what a taste may show](#what-a-taste-may-show)).

A reader takes the pointer, then the generation it names, and takes the
profile only when every piece is there. A retired generation stays
readable for the 10-minute grace, so a reader part way through it when
a writer wins still reads it whole; if a reader is slower than that and
the generation is gone, it starts over once on the pointer as it is then.

A rebuild that stops part way, at any step, changes nothing a reader
sees: the previous generation stays active and whole, and the partial
one is swept once it is an hour old. A writer that wakes after its
staged generation was swept cannot activate it, because activation
needs the row to be live.

Each activation and sweep locks the pointer row first and then the
generation rows, each in a statement of its own before the statements
that decide. On an engine that reads each statement as of its start
(PostgreSQL at `READ COMMITTED`), the deciding statements therefore see
a concurrent writer's or sweep's outcome.

> [!NOTE]
> The grace and the abandon age are measured on each node's clock. They
> are minutes and an hour so that ordinary clock skew between nodes
> cannot make a sweep delete a generation still in use.

#### When a profile is built again

A ranking stores the taste again, with a new profile, when the stored
one:

- is missing, does not read whole, or is of another format;
- belongs to another space than the ranking reads, or was measured by
  another calibration version;
- was built while fewer than half of the seed works had a vector (a
  fresh library whose first taste is stored before it is embedded);
- was grouped by another grouping version (`SemanticProfile::grouping`,
  0 for a profile stored before profiles carried it). The radar and My
  Taste still show such a profile, and queue the patron's candidate
  fetch, which builds it again by this release's grouping without
  waiting for a refresh or a change to the library.

A book whose vector is of another space or length than the profile has
no fit. That is reported as such and never as a fit of 0: the radar
answers `rebuilding`, a search keeps the stores' order, and a ranking
builds the profile again before it scores.

#### The held works' titles

A taste reads the same few things of every held work: its authors,
narrators, genres and series, the identifiers that mark a store's book
as owned, who holds it, which edition stands for it, and whether the
library holds it as a narration, a dramatisation or both, each bought or
only included with a membership. The library
keeps that per work in `taste_work_rows`, one row with the work's title
record as JSON and its SHA-256, so a build reads one narrow table
instead of every held work's works, editions, listings, holdings,
credits and series. A work's synopsis is not in the row; the taste loads
it with the rest of the work for its seed works only (at most 10,000).

The rows are kept current work by work:

- The [library index](jobs.md#library-index) refresh writes them for the
  works it refreshes, so the events that announce a book added, removed,
  linked, updated or acquired refresh that book's row, a podcast
  episode's under its own work. A metadata fill refreshes the work it
  filled. Adding one book costs one book's reads.
- Some writes to a listing announce no event, so each refreshes the rows
  itself: a rescan that only corrects a listing's categories, attaches
  an identifier or finds a membership title bought, and store text
  (subtitle, series id, cover) filled after
  the listing was resolved. The listing's work is followed under its own
  id, a podcast episode's too, and only when its row says somebody holds
  it. A title that still matches its checksum moves no counter.
- A refresh that fails after such a write (or a metadata fill) committed
  is done again. The write marks the held work in its own batch
  (`taste_row_marks`; a metadata fill, whose writes commit one by one,
  marks it before its first write and again with its last),
  and a refresh of the work removes the mark in the batch that writes the
  work's row. Each marking write gives the mark a new token, and the
  refresh reads the tokens before it reads the work and removes a mark
  only while it still carries the token it read, so a write that commits
  while the refresh runs keeps its mark, whatever the clocks say. Each heartbeat refreshes the works marked more than a
  minute ago, up to 200 at a time, so the row catches up without another
  write to the work.
- A refresh derives the title again and writes it with its stamp, unless
  a later refresh already wrote the row. The batch that writes it
  compares the checksum with the row's as that batch finds it: the same
  checksum moves no revision, and a held title that was added, removed or
  changed moves the `*held` revision in the same batch and marks the row
  with the revision's new value (see
  [input revisions](#input-revisions)). Two refreshes of one work that
  overlap therefore each count what they replace.
- A title wider than one piece the database plugin carries continues in
  `taste_work_row_parts`. A reader joins the pieces and checks the
  checksum.

The titles are read from the library's model, the way every build read
them before, in three cases: the rows have no finished build yet (a new
library, a database copied to another backend, or a release that changed
the row format, `TASTE_ROWS_LAYOUT`), which the index rebuild then
provides; a row does not match its checksum; or a row does not parse.
The works with such rows are refreshed, so the next read finds them
right.

The household's titles are the same for every subject, so each daemon
keeps them in memory once it has read the rows, beside the `*held`
revision it read them at, and shares them with the jobs that follow: the
fetch, its check when an input moved, the ranking, the wishlist ranking,
and the same jobs of other subjects.

- While the `*held` revision reads as it did, a build reads no row.
- When it has moved, the build reads only the rows that changed. The
  batch that moves the revision also writes its new value on the row it
  changed (`taste_work_rows.rev`, indexed), so the daemon asks for the
  rows with a `rev` above the revision it kept and puts them in place of
  the kept ones: a held title replaces the kept one, an unheld work's
  empty row removes it. Adding one book to a large library costs the
  next build one row.
- A daemon that has just started reads every row once. So does one whose
  kept revision is above the stored one (the rows were built again from
  nothing), once: it then keeps the titles at the lower revision.
- A changed row that does not match its checksum is read from the
  library's model for that work alone, and refreshed.
- A work joined into another takes its row with it. The join marks the
  row of the work that stays, and the build drops every kept title whose
  work `entity_merges` says was joined into a changed one.
- Six hours after a daemon last read every row, it reads them all again.
  The changed-rows read trusts that the revision only counts up; this
  bounds how long titles can stay wrong when something broke that
  without a trace, such as a database restored under a running daemon.

Every batch that changes a held title takes the revision's row, so the
rows marked up to a revision are all written by the time a reader sees
that revision. Titles kept at one revision plus the rows marked above it
therefore miss no change, on every node, each with its own kept copy.

While the rows have no finished build, the titles read from the model
are kept for two minutes instead, and used only while the `library` live
topic and the catalog counter read as they did.

`a_pass_reads_the_library_within_its_budget` in `bookclerk-discover`
holds the cost in place over a seeded library of 300 held works. It
fails when reading the titles from the rows costs more than a third of
reading them from the model (in round trips or bytes), when the taste
build, the ranking or the wishlist ranking of one pass goes over its
budget of round trips, rows and bytes, when refreshing one new book
does, or when the build after that book reads more than its one row.

> [!NOTE]
> The wish weight, the group counts and the naming thresholds are first
> settings. The scale's two ends and the best-axis score were chosen by
> the [taste evaluation](taste-evaluation.md), on one model and one
> library's books.

### Searching by meaning

Once a model serves the library, its work vectors answer two more
questions, both in the Library:

- **What a search is about**: `GET /api/library/works?q=…` finds works by
  the words in their names and by what their descriptions are about, in
  any words and any language the model knows, in one order
  ([Library search](library-search.md)). This section is the half that
  reads meaning.
- **More like this**: `GET /api/library/works/{id}/similar` lists the
  held works closest to one work, most alike first.

`GET /api/library/works/meaning` says whether each is `ready`, has
`no_model`, or waits while the library is `embedding`. The web app asks
it before it lists similar works or says that the search box takes a
description.

**The index.** Each node keeps the work vectors of the serving space in
memory as one flat matrix of unit-length rows. A matrix keeps ordered work
ids and their scores for up to eight recent queries, with a combined 4 MiB budget for query
text and result storage. Paging an interleaved search reuses its ranking.
The least recently read rankings leave first. A single result larger than
the budget is returned directly. Replacing the matrix drops its cached
rankings. Up to two blocking workers score distinct queries at once. Requests
for an in-progress query share its result. Cached pages use no scoring slot.
The scan computes exact scores. The `embeddings` table stays the one
durable copy:

- The matrix is built on the first question, from one keyset read of the
  space's work vectors.
- The read runs in a task of its own, so a request that stops waiting
  does not throw it away, and the node reads the matrix when it starts
  with a model and after each `discover_embed` job: on a large library
  the first read takes longer than a request may wait.
- At most every 5 seconds a question compares the space's row count and
  newest write with what the matrix was built from, and rebuilds it when
  they differ. The node that ran `discover_embed` looks at once. Where a
  rebuild is slow, the looks are further apart: 20 times as long as the last
  rebuild took, up to a minute. While a library is embedded its vectors
  change all the time, and a small server would otherwise spend its time
  reading them again.
- A library of 10,000 works at 384 numbers takes about 15 MB.
- Beside the matrix lie the vectors of the works' transcripts, 1.5 KB for
  each work that has one, which only a search reads. When one comes or
  goes, the matrix of the works' own vectors stays as it is and only the
  cached rankings go.

**Which space is read.** Both read the space that
[serves](#which-space-serves). A scan adds works without vectors, which
costs a model's space its cover until they are embedded, and rankings
fall back to the stand-in meanwhile. These routes do not: while the
stand-in serves they read a model's space that holds vectors for at
least 9 in 10 works (this node's model first), so a search misses only
the newest books for the minutes their embedding takes. A search
also queues `discover_embed` when the model's space does not
serve.

**The query.** A search embeds its text with the library's model as a
*query* (models that tell queries from passages get the right prefix).
The node that answers must run the model plugin; the model has 15
seconds, which covers a sleeping plugin loading it. The vectors of the
last 32 queries are kept, so the pages of one search run the model once.
Only the start of a longer text is embedded, up to 1,600 characters.

**What matches.** A model's cosines sit in a narrow band, so no fixed
cosine separates a match from the rest. A work matches when its
similarity to the query stands at least one standard deviation above the
mean over the whole library. Matches come best first, ties in work id
order, so pages agree.

How far each stands above the mean is its score in the
[blend](library-search.md#the-blend), which asks for more than one
deviation beside books that hold every word of the query.

**When it is not ready.** A search goes by its words alone, and More like
this answers `200` with a `state` and no works.

| Case | A search | More like this |
| --- | --- | --- |
| The node that answers runs no model plugin | By words | Lists works when a model serves the library, else `no_model` |
| Model present, library not embedded with it yet | By words, and queues `discover_embed` | `embedding` |
| Model did not answer in time | By words | Not affected |

More like this compares two stored vectors, so it needs no model on the
node that answers. It lists only held works inside the caller's
[patron scope](../guide/sharing.md#limit-what-a-patron-sees), and a work outside the scope
answers `404` as its own page does.

#### What a taste may show

A profile is a summary of its works. Its axes, their names (a series, a
phrase, a genre, a title), strengths, counts, confidence and every fit
read against it come from all of its works together, so a work cannot
be taken out of what a profile shows after it was built. The contract
for a patron with a [patron scope](../guide/sharing.md#limit-what-a-patron-sees):

1. **Built from what they may see.** A patron's profile is built only
   from works their scope shows and from their own wishes
   ([what a patron may not see is no seed](#taste-axes)). Another
   patron's wishes never enter it; only the operator's taste, which is
   the library's, takes everyone's.
2. **Shown only while that holds.** The radar, My Taste and a search
   ordered by taste show a patron's profile only when every work in
   it, on an axis or unplaced, is one their scope shows now, or a wish
   of their own for a book nobody holds (`shows_only_visible` in
   `crates/bookclerkd-works/src/taste_radar.rs`). Otherwise they show no
   taste at all, with `state` `rebuilding` (a search is ordered without
   it), and queue the patron's taste to be built again. The check reads
   the scope and the library's page index on every request, before any
   kept profile is used, so a scope narrowed, or a work retagged so the
   scope hides it, takes effect at once, without waiting for the
   rebuild.
3. **One patron's taste is theirs.** Each reader reads their own
   subject's profile and choices; the profiles kept in memory are kept
   by subject, so one patron never sees another's axes, names or
   choices.
4. **Titles as well.** On a profile that passes, a work the scope hides
   is still never named.
5. **A wish is judged like a book once the library holds it.** A wish
   for a book nobody holds has no row a scope could show or hide, and
   the patron wrote it, so it is theirs to see. A wished work the
   library holds is judged by the scope like any other: hidden, it
   hides a profile built before the rule, and the taste built again
   leaves it out (`hidden_members`).
6. **The caller is who they are.** A caller whose preferences key names
   no Discover subject is refused (`403`), never read as the operator,
   whose taste and shelves are the whole library's.

A scope that cannot be read shows no taste. The operator has no scope
and sees the library's taste whole. A person removed from the library
has their feed, candidates, taste pointer, every generation and their
choices deleted together (`forget_discover_subject`), and that moves
their revision, so a build or ranking of theirs still running stores
nothing.

### The taste radar

A book's page shows how well the book fits each part of the viewer's
taste, as a radar: `POST /api/discover/taste/radar`
(`crates/bookclerkd-works/src/taste_radar.rs`).

**Axes.** The axes are those of the viewer's stored
[taste profile](#the-taste-profile): the same ones their shelves are
ranked against, so the chart explains the shelves. They are the
viewer's books and open wishes grouped by meaning, one to six of them.
Each spoke is one fine interest, never a whole broad group, or one of
the book's own genres. Up to six are picked for the book (`picked`):

1. Four spokes (`taste`) show the parts that weigh most in the taste.
   They are shared out among the broad groups ([Grouping](#taste-axes))
   by weight: each group gets its whole share rounded down, then the
   largest remainders get one more, and no group gets more spokes than
   it has interests. A taste of six interests or fewer is a group per
   interest. The book's narrowest genres pick which of a group's
   interests fill its spokes: first those whose works carry one of them
   where the book's `position` is above 0, the closest match first,
   then the heaviest. A genre is matched by its place in the store's
   ladder (the rung above it and its own, so "Adventure" under Science
   Fiction is not "Adventure" under Westerns), and an interest carries
   it when at least a third of its weight does and twice the genre's
   share of the whole taste, so "Science Fiction" in a reader of science
   fiction picks nothing. A taste of science fiction twice as heavy
   as its thrillers shows its technothrillers for a technothriller and
   its heaviest thriller interest for anything else.
2. The other spokes (`book`) are what the book is that those leave out:
   the interest it ranks by on the shelves, then interests that carry
   its genres wherever it sits, so a book filed under a genre the taste
   holds elsewhere shows how far it is from those books.
3. Then up to two of the book's narrowest genres that no spoke drawn
   stands for are spokes of their own (`genre`, id `genre:` and the genre's
   path in lower case, such as `genre:science fiction > cyberpunk`). The book sits on such a spoke in full (`position` and
   `score` 1), and its share is how much of the caller's taste carries
   the genre, other than the book itself, often none, so a book of a
   kind the reader does not hold shows the gap. Its `books` counts the
   taste's works that carry the genre and its `provenance` says whose
   they are, as an interest's does. It has no examples, adds
   nothing to a ranking and is never `ranked_by`. A store title's
   genres pick these spokes whether it is sent alone or beside a work
   that has none. A genre that a third of the taste carries is no gap
   in it, though no one interest carries it more than the rest, and has
   no spoke.
4. Any room left goes to interests where the book's `position` is above
   0, the highest first, so a radar draws fewer than six spokes when the
   book sits inside no other fit.
5. Spokes of one broad group sit side by side, the heaviest group's
   first, and genre spokes last.

An interest named after one work ("Like *title*", when its works share
no genre or words) is a spoke only while that work is one the caller
finished or rated: otherwise nothing says what the spoke is about. The
interest the book ranks by is the exception: it is always a spoke, so
`ranked_by` always names one. When no spoke is left (every interest is
named after a work the caller has not finished or rated, and the book
ranks by none and names no genre) the answer is `no_taste`.
Every spoke's share is against the heaviest interest's part of the
taste (below), which is 1; a genre spoke's leaves the book itself out,
so it can differ between books of one genre. A genre the book has is not
drawn as a spoke of its own where an interest drawn is named after it or
after a rung above it in the store's ladder ("Family Life" beside a
drawn "Children's Audiobooks"), or where a genre spoke already drawn sits
under the same rung or has the same name ("Dramatizations" under Fantasy
and under Science Fiction): similar spokes are drawn once. The web app
draws three or more axes as a radar and one or two as a row each, and
marks a spoke shown because the book is near it and a spoke that is a
genre of the book. It opens on the tile of the interest the book fits
best, never a genre spoke's, which reads a full fit and says nothing of
where the book sits in the taste.

A library work the library knows only the title of (no genres,
description or series) is measured by the store listing's text when the
request sends one that says more than a title and authors (a genre, a
series or a synopsis), as its own vector, embedded from the title alone,
says nothing. It is still found in the taste by its id and its own
vector: a work of the taste's own embedded again since the build
answers `rebuilding`, the share its own vector has of its axis is taken
out before the listing is measured, and it is left out of its own
examples. Where the listing's text cannot be embedded on the node, or
the model or store does not answer, the work's own vector is measured
instead. So the same work sent by id
alone and with its listing's text can have two fits at one
`profile_revision`; every other work has one.

**Score.** A book's score on an axis is its fit on
[the axis's scale](#the-scale-of-an-axis), before the axis's strength.
It is read from the profile, so it is the fit a ranking gives the same
book for the same `profile_revision`, which the answer carries, except
for a title-only work measured by its listing's text (above), which a
ranking measures by its own vector.

**Position.** `position` is the same point on the axis's scale before
the score clamps it to 0 to 1 (`AxisScale::position`): 0 where a fit
starts, 1 as close as the axis's own works, and below 0 the further
the book's closeness falls below where a fit starts (the scale's lower
end). A book that fits one axis scores 0 on the others, and its
positions still say which of them it is nearer. On an interest the
radar draws, the position is then lifted by half the share of the
interest's weight that carries the book's genres (the same share that
picks the spoke, with the book itself left out, so a book of the taste
does not lift itself), so a book the store files with an interest's works
moves out along its spoke even where its description reads unlike
them: one all of whose works carry the book's genre lifts it by 0.5.
The score, and what a ranking adds, keep the text's fit. Nothing is
ranked by the position.

**Contribution.** What an axis adds to the book's place on the
viewer's shelves is `contribution`: the score times the axis's pull
(half, and half of its strength) times `importance_factor`, the factor
for what the viewer asked of the axis on [My Taste](#my-taste) (0.5,
1 or 1.5). A ranking takes the largest; `ranked_by` names that axis,
which need not be the axis of the largest score. The score itself is
never weighed.

**Strength and share.** Each axis also carries its strength in the
viewer's taste, which a ranking reads, and its `share`, how much of the
taste it carries. Both are properties of the taste, not of the book.
On the radar the share counts each of the viewer's works in full in the
interest it belongs to, and lends it to each other interest by a tenth
of the share of that interest that carries its narrowest genres, the
whole shared out over those; an interest's part is the sum by the
works' weights. A work is not lent by how alike the texts are, and only
a little by genre: interests near a heavy one, or sharing a broad genre
with it, would borrow from every work of it, and five books would be
drawn level with forty-five. The share is the square root of that part over the
heaviest interest's, so the heaviest interest is 1. It is worked out once for each
profile and kept with it in memory. The web app words it ("one of the
strongest parts of your taste"), so a few heavy wishes do not read as
outweighing a shelf of books.

**Book share.** `book_share` is the book measured the same way: shared
out over the viewer's interests by where it sits on each (with the
genre lift, cubed), with each genre spoke a full part, and its part on
the spoke scaled as the taste's are (over the heaviest interest's part
of the whole taste, square root). One book leans much further than a
whole taste, so the shape is then drawn with as much area as the
taste's outline over the spokes drawn (the same sum of squares), and
only as far out as the book
comes to the taste: times its highest lifted position, from 0 to 1. A
book unlike every interest draws small whatever its mix, while one as
close as an interest's own works has as much as the outline. The two
compare by where they lean: the book passes the outline on a spoke
where it is more of that part than the taste is, and a book that fits
nothing is 0 on every spoke. It is at most 1, the rim: a book that is
all of one small interest reaches the rim there rather than many times
past the chart.

**Confidence.** Each axis also carries its confidence,
`ProfileAxis::confidence()`: `n / (n + 2)` for its works counted by
weight, so two equal works give 0.5 and eight give 0.8. It tells the
reader how settled an interest is and changes no score. `books` is
`ProfileAxis::support()`, the number of works behind the axis.

**Reading it.** A score says how alike the book is to the works of one
part of the viewer's taste, on that part's own scale. It is a relative
affinity: not a chance that they would enjoy the book, and not
comparable between two people. The web app says it in words ("very
close to", "close to", "some overlap with", "little overlap with") and
shows no number. A book close to two parts scores on each by itself;
nothing is added up. A taste of one or two parts is drawn as a row
each, and one with no axis in the model's space shows no radar. When
the book has little overlap with every part the chart is nearly empty,
and a line under it says that this is how alike the book is to their
books and wishes, not a guess at whether they would enjoy it.

**Drawing.** The book's teal shape is drawn by `book_share` and the
taste's brick shape by `share` (with a dashed edge), both filled, on one scale from 0 at the
centre to the larger of 1 and the largest of either at the rim. Their
overlap (the book's shape clipped to the taste's) is filled a step deeper,
so the match reads at a glance, and where the book reaches past the
taste's shape it is more of that part than the taste is. A taste of one or two axes draws the same two values on the same
scale as a bar and a mark on a row each.
The overall closeness is said in words under the chart. Each axis answers a pointer, focus
or tap over its whole wedge, out to the chart's edge, so an axis near
the centre is as easy to reach as one at the rim. An axis name takes up
to three lines of 14 characters: it breaks between words, a word longer
than a line is hyphenated (at its own hyphen, else at a syllable's end
near its middle, as in "Techno-thrillers"), and only a name longer than
three lines ends in an ellipsis. The names are drawn outside the wedges'
buttons, since a very long one is cut short on the chart; each button
says the whole name.

**Nearest books.** Each axis names up to three of the viewer's works
nearest it (`examples`). An example's `title` is the title proper: when
the work's display title ends in its cover edition's subtitle after a
colon, the subtitle is taken off and sent as `subtitle`, so "Path of
Daggers: Book Eight of The Wheel of Time" is listed as "Path of
Daggers". An example the library holds where the caller may see it is
`held`; a wish for a book the library does not have is not. Both carry a
`cover_path` when there is a cover: a held one its Library cover, a wish the
one on the Wishlist, else its store listings' (in a language the viewer reads,
where it is sold in one). The tile lists each with a
small cover to the left of its title, which opens that book's page. Every
axis's tile is laid out in one cell with only the shown one visible, so
the tile is as tall as the longest of them and nothing under the chart
moves as the shown axis changes.

**Names.** An axis the viewer renamed on their [My Taste](#my-taste)
page carries their name.

**The book.** A library work is sent as `work_id` and read from the
node's index of work vectors; a work outside the caller's
[patron scope](../guide/sharing.md#limit-what-a-patron-sees) answers
`404`. When `work_id` is sent, the work's own vector is measured and
whatever else the request says of the book is not read, so one work has
one fit however it was reached; a card that carries a work id sends it.
The one exception is a work the library knows only the title of, which
is measured by the listing's text the request sends (above).
A work that is one of the taste's own is measured against its
axis without itself, and one embedded again since the profile was built
answers `rebuilding`
([a taste's own works](#the-taste-profile)). A store title the web app
knows the work of (the caller's own wish, a holding, or the catalog's
work for it) is sent as that work, with its text as well: it is placed
as that work, without itself on its axis and never among its own
nearest books, so a book another patron wished for, which the operator's
household taste counts, is not its own best match. The caller may see a
work their taste wishes for whatever their scope hides, and while the
work has no vector yet its text is measured instead, still without the
work among the examples. A work the caller may neither see nor counts as
a wish is not refused when the text comes with it: the text is measured
as a title sent alone is, and nothing of the work is shown. A store title is sent as its title, authors,
series, genres and description (at most 16 KiB together). Its text is
the one a candidate is embedded from (authors and series only when it
has neither genres nor a description), and the vector is looked for in
this order:

1. The vectors kept in memory beside the
   [store search](#ordering-a-page-with-its-meaning) vectors.
2. The vector a ranking stored for the same text, so a title on a shelf
   is measured from the vector it was ranked with, on a node with no
   model too.
3. The node's model, within 15 seconds, when its space is the
   profile's. That vector is kept in memory only.

**Examples.** Each axis names up to three of its works, books or wishes,
nearest the book first, how many works make the axis, and whose they
are (`provenance`: `own`, `library` or `mixed`). Each example carries
its evidence. The book is never its own example.

**What a caller may see.** The radar holds to
[what a taste may show](#what-a-taste-may-show): a profile with a work
the caller may not see is not shown, and the answer is `rebuilding`.
On a profile that passes, a work the scope hides (only ever a wish of
the caller's own) is still not named as an example, and an axis named
after one ("Like *title*") is shown as "From the library's shelves".

Profiles are kept in memory with their works' titles, by viewer,
weighing, profile revision and index (32 entries), until the viewer's
taste is stored again or the index is rebuilt. After a rebuild of the index
only the works whose vectors changed are read again; after a new taste, all of
them. When several lists of a page ask for the same profile at once, one of
them reads it. The stored taste is kept as decoded by its generation, so a request reads only which generation
is active. The radar keeps the
profile as stored; a search keeps it weighed by the viewer's choices
(`SemanticProfile::weighing_choices`), so its order follows what they
asked of each axis as their shelves do. The radar writes nothing to the database.

| `state` | Meaning |
| --- | --- |
| `ready` | `axes` places the book |
| `no_taste` | No stored taste yet, the stored taste names no seed work (an empty library), or the viewer's books and wishes make no axis |
| `no_model` | No model serves the library (for a store title never embedded: none on this node) |
| `embedding` | The library, or this work, is not embedded with the model yet |
| `rebuilding` | A taste is stored, but its profile cannot place this book: it is of another model or is being built. The next ranking replaces it |

### The taste match

Every list of books says how well each goes with the viewer's taste, as one
percentage: `taste_match`, 0 to 100, on the Library's works, store search
results, shelf cards, wishes, the request queue and the books of a series or
person page (`crates/bookclerkd-works/src/taste_match.rs`). A series, a
person, their tiles and the similar ones carry the average of the matches known among their
books, when at least two are. The field is absent when the match is not
known; it is never 0 for that.

**The number.** It is the fit shelves are ranked by: the largest of
the book's contributions, over the axes of [its radar](#the-taste-radar).
Straight lines between fixed points turn that fit into a percentage:

| Fit | Match |
| --- | --- |
| 0 | 0 % |
| 0.5 | 60 % |
| 0.7 | 80 % |
| 1 and above | 100 % |

The points are a judgement checked against one real library of 1,750 works,
363 of them held: 44 % of its own books reach 80 % and about 70 % reach
60 %, against 14 % and about 40 % of the pooled books it does not hold. The
line only relabels the fit, so an order by match is the order by fit, and
books of one percentage can still differ. Nothing reads the percentage
back.

**One book, one number.** A library work with a vector in this node's index
is measured by that vector, without its own share when it is part of the
taste. Any other book is measured by the vector of the text a shelf candidate is embedded from. A
work embedded again since the profile was built has no known match until the
profile follows it.

**No list asks the model.** A list shows what is measured already. A store
result nobody ranked has no vector and so no match. The web app asks for
those once the page shows, with `POST /api/discover/taste/matches`: up to 48
books, each named as [the radar](#the-taste-radar) takes one, answered in
order with `null` where the match stays unknown. The route has the model
embed what is missing, in batches kept as they finish, for at most 3
seconds in one of the two slots store searches share; `pending` says that
more will be known shortly.

**Order and filter.** `sort=for_you` on `GET /api/library/works` puts the
best match first and works with no known match last, by title. The `match`
filter (`60` or `80`) keeps works shown as at least that, and combines with
a search, which keeps its own order. The page index holds nobody's taste,
so both read the ids the other filters let through, measure them in memory
(once for a profile and an index) and read one page of rows. Such a list
has no revision: every load reads it again. On
`GET /api/discover/search`, `sort=for_you` and `min_match` work on one page
of the stores' own order at a time, and first have the page's unknown
results embedded within the search's budget. Until the library can search a
catalog of its own, a better match can still be on a later page.

**Who sees one.** The numbers are the caller's own, under the rules of
[What a taste may show](#what-a-taste-may-show), checked on every read: a
patron whose taste holds a work they may no longer see gets none until it is
built again. A listed book whose work the library holds but the patron's scope hides
is measured by the text the list shows, as one the library does not have,
never by the hidden work's own vector (`books_in_scope`). A caller with no taste, and a node without the library's
embedding model, get none; the order is then by title and the filter leaves
nothing. The web app leaves the match out for a book the viewer started or
finished, and everywhere with `show_taste_match` off.

### My Taste

A patron's **My taste** page (`/taste`) shows the axes of their stored
[taste profile](#the-taste-profile) and lets them correct it
(`crates/bookclerkd-works/src/my_taste.rs`). What they say is kept apart from
the derived profile, so a rebuild never loses it
(`crates/bookclerk-library/src/store/taste_choices.rs`).

The page shows a profile built in the node's model's space even while
works added since (a candidate fetch's store listings) wait for their
vectors: the profile is as true as it was. The radar, which must place
one book among the library's vectors, answers `embedding` meanwhile.

The tables:

| Table | Holds | Applied |
| --- | --- | --- |
| `discover_taste_axis_choices` | A name and an importance for an axis, by its stable id | When the profile is read |
| `discover_taste_exclusions` | Works left out of the taste | When the profile is built |
| `discover_taste_settings` | Whether the library's shelves may stand in (`library_prior`), and when a build choice last changed (`changed_at`) | When the profile is built |

**Routes.** Each answers the page as it stands after the change.

| Route | Does |
| --- | --- |
| `GET /api/discover/taste` | The axes (the fine interests) with up to 24 of their works each, heaviest first, and `groups`: the broad groups the radar draws, each with its axes' ids, heaviest first, and its `share`; each axis's strength, `share` (the page's weight bar), importance (and the `importance_factor` a ranking applies), `pull` (what a ranking multiplies a book's fit by, importance included) and name; the works left out; the library setting |
| `PATCH /api/discover/taste/axes/{axis_id}` | Renames an axis (`name`, at most 60 characters; `null` gives back the profile's) or sets its `importance` (`less`, `usual`, `more`). The axis must be on the caller's current profile |
| `PUT /api/discover/taste/exclusions/{work_id}` | Leaves out a work on the caller's current profile that they may see |
| `DELETE /api/discover/taste/exclusions/{work_id}` | Takes a work back |
| `PATCH /api/discover/taste` | Sets `library_prior` (`on`, `off`) |
| `DELETE /api/discover/taste/choices` | Forgets every choice |

**New interests.** An interest all of whose works first showed up
among the taste's newest 20 is marked
**New** (`new` on the axis; `ProfileAxis::new`), when at least 20 other
works arrived before them. A work is among the newest 20 only while
fewer than 20 others are at least as new, so books bought the same day
an account was linked count as old. A work with no date counts as older
than every dated one, so a taste with fewer than 20 dated works, or
none, marks nothing new. An interest at least half of whose works the
profile built before already had, in an interest that was not marked
or in none, loses the mark (`SemanticProfile::continuing`): an old
interest whose books were listened to again or that split in two, or
one new book paired with an old one, is not new. The first
profile a taste has marks nothing. The mark is set when
the profile is built and goes once about ten newer works have come
in. It is stored only when set, so a profile without one is stored as
before.

**Chart.** Above the interests the page draws the taste as a treemap, a
sunburst or packed bubbles: each broad group a region, each interest a
part of it sized by its books. The patron picks the chart on the page or
under **Preferences**. It is kept as `taste_chart` (`treemap`,
`sunburst`, `bubbles`; `treemap` by default) in their preferences
(`GET` and `PATCH /api/preferences`), so it follows them to every
device. The layouts are in `ui/src/lib/tasteChart.ts`.

**Groups.** The page lists the interests under the broad groups the
radar draws, each group headed by its name. A taste of six interests or
fewer lists them without headings. A choice is made for an interest,
never for a group.

**Names** are applied by axis id wherever the profile is shown (this
page and the [radar](#the-taste-radar)), never written to the profile.

**Importance** multiplies how much an axis counts when shelves are
ranked: 0.5 for `less`, 1 for `usual`, 1.5 for `more`
(`TasteImportance::factor`). It is applied when the profile is read, so
it needs no rebuild. These are first settings, not measured.

**Building again.** Leaving a work out, taking it back, changing the
library setting, or a reset that undoes either, records `changed_at`
and queues the caller's `discover_candidates` fetch 5 seconds later, so
several changes fold into one. That fetch stores the taste again. The
page reports `up_to_date: false` while `changed_at` is newer than the
stored taste, and a ranking that finds the stored taste older than
`changed_at` builds it again before it ranks.

**What the builder does with them** (`load_subject_taste` and
`ranking_taste` in `crates/bookclerk-discover/src/precompute.rs`):

- A work left out is no seed: it is taken from the books, the listening
  and the wishes the taste is made from, so it is on no axis and seeds no
  store query. It still counts as held, so it is not offered as a book to
  buy.
- With `library_prior` `off` the library's books are not blended in.
  A patron with nothing of their own then has an empty taste of their
  own, and their shelves come from the starter genres until they have
  books or wishes. This holds for every patron, with or without a linked
  identity. The operator's taste is the library's, so the setting does
  not apply to them.
- Importance is put on the profile's axes when a ranking reads it
  (`SemanticProfile::weighing_choices`). Each axis takes its own factor
  (0.5, 1 or 1.5, kept within 0.25 and 2 whatever is stored), which
  multiplies the pull the evidence gave it: a choice for one axis changes
  that axis alone, and a patron with one axis can still make it count for
  more or less beside authors, series and the rest of a ranking. A score
  for similarity can then pass 1. The stored profile and its revision do
  not change.
- The axis a book **ranks by** is the one its score comes from (fit times
  pull, `BookFit::best_axis`). The similar shelf shares its row by that
  axis. It is not always the axis of the largest raw fit
  (`BookFit::closest_axis`), which is what the radar draws: the radar
  shows the profile's own fits, without a patron's importance.

**The library's share declines and is bounded.** While fewer than five
things are known of a patron (their books and listens, the works they
wish for, and the books they rated, low ratings included), the library's
other books blend in. They count 0.5 of an own book beside one such
thing and less with each further one (0.375, 0.25, 0.125), then not at
all (`household_blend_weight`). All of them together never weigh more
than eight books that are only held would (`HOUSEHOLD_PRIOR_MASS`, 4
points, shrinking in the same steps), so in a library of hundreds each
counts for very little (`household_book_weight`). The bound is on what
the books weigh as seeds, their listening included, not on how many
there are: a book the household finished and rated weighs eleven times
one that is only held, and a count alone let sixty such books weigh 22
points beside a patron's three wishes at 1.5 each. These are first
settings, not measured.

> [!NOTE]
> The bound is on weight. The library's books still take part in the
> grouping of a patron's works into axes while they blend in, so a large
> library can still decide which axes a patron with two books has.

**Kept choices.** A choice belongs to an axis id. An id is born from the
work at the middle of a new axis and is carried from then on
(`SemanticProfile::continuing`): a rebuilt axis keeps the id of the
earlier axis it continues, which is one made of mostly the same works
(at least half of the works of either are in both, each counted once
whatever it weighs), or one it grew out of or shrank from (most of the
smaller is inside the larger, two works at least, and the two point the
same way, cosine 0.9). So an id stays when every weight changes, when
the axis gains works, and when its middle work leaves or is left out.
Of all pairings of new axes with earlier ones the most alike in all is
taken, and an id is given once. Two axes that merge keep the id of the
one more like the result; an axis that splits leaves its id with the
part more like it and the other part is new. A choice for an axis that
is gone is kept and applies again if an axis with that id returns (the
same middle work). A profile of another model is compared by works
alone.

**What a caller may see.** As on the radar, the page holds to
[what a taste may show](#what-a-taste-may-show): a profile with a work
the caller may not see is not shown (`state` `rebuilding`, no axes), and
a rebuild is queued. On a profile that passes, a hidden work (only ever
a wish of their own) is not listed or named. A hidden work cannot be left out, so the route cannot be used
to learn whether one is on the profile. A left-out work that is now
hidden is listed as "A book you can no longer see".

### OSV / `paste`

`lofty`, the tag library `bookclerk-media` uses, pulls crates.io `paste`
1.0.15 as a **compile-time proc-macro**, so it is in `Cargo.lock`, which
OSV scans. That crate is **unmaintained**
([RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436.html):
INFO, no CVE, no patched release). There is no crates.io drop-in under the same
name; renaming to maintained [`pastey`](https://crates.io/crates/pastey) would
still leave OSV matching the lockfile package name `paste`. Bookclerk therefore
keeps the registry dependency and records a narrow, dated ignore in
[`osv-scanner.toml`](../../osv-scanner.toml) (`ignoreUntil`). That ignore filters
the INFO finding from the *actionable* scan result; the `paste` package remains
in the lockfile. Revisit when upstream depends on `pastey` (or drops `paste`)
directly, or when the ignore expires.

## Recommendation ranking

Candidates are **unowned** storefront hits (plus open wishlist items), scored by:

1. Storefront origin (related / series / author / catalog search)
2. **Series completion** — own some of a series → boost unowned siblings; prefer
   the next index; stronger when the series is actively listened to, and
   stronger still when multiple books in that series have listening activity.
   Listening weight is driven by **absolute hours heard** (soft-saturated), with
   percent complete only a secondary bonus — so 50% of a 30‑hour book outweighs
   50% of a 3‑hour book. Finished titles still get a completion bump on top of
   hours listened.
   A candidate counts toward a series only when its storefront lists it in
   that series. Audible's series keyword search also returns loose matches,
   so the Audible plugin keeps only results whose own series has the same
   name. Names are compared without a leading article or trailing generic
   words such as "Series" or "Sequence", so "The Dune Sequence" matches
   "Dune" but "Midnight World" does not match "Midnight".
   The Audible plugin asks, in order, for the seed's series, more by its
   author (at most a third of the requested size), the best sellers of the
   narrowest genre of each of the seed's genre ladders (*Alternate
   History*; at most three genres, deepest first, taking turns, never a
   *Tie-Ins* category, and a third of the requested size, without the
   seed's author), the titles Audible lists as similar to the
   seed (`/1.0/catalog/products/{asin}/sims`, its "listeners also
   enjoyed"), and then more by its narrator, and keeps that order when it
   cuts the list to the requested size. A prolific author's catalog alone
   would otherwise fill the answer, and for some authors every similar
   title is theirs too (all of Audible's similar titles for *The Man in the
   High Castle* are by Philip K. Dick). It never keyword-searches the seed's title: that matched
   words, not books (*The Great Hunt* found *Turkey Hunting for Kids*).
   A narrator's other titles are kept only when one shares a top-level
   genre (the first rung of an Audible genre ladder) with the seed, looked
   up by the seed's ASIN; a seed with no ASIN or no genres gets none.
   Narrators also record children's books, so the narrator of *The Silent
   Patient* brought *Panda Panic*.
   A [dramatisation](#dramatisations) gets no series points, and no place
   on **Finish these series**, when more of the held books of the series
   are narrations than dramatisations, or when any is a narration and
   the taste passes dramatisations over.
3. Liked **authors and narrators**. A candidate gets points for the
   strongest of its liked authors only (one person however a store spells
   the name, so *C.S. Lewis* is *C. S. Lewis*), rising with that author's weight
   and saturating at 3 (narrators at 2): `most × (1 − e^(−weight / 3))`
   (`liked_person_points` in `bookclerk-discover`). A second liked
   author on the same book adds a reason but no points, and an author the
   person has read many books of cannot push every other book off the
   shelf. With a taste profile, the points also follow the candidate's
   fit to the taste's axes: none at a fit of 0.25 or less, rising evenly
   to all at 1 (a book as close as an axis's own; `liked_person_share`).
   A liked author's book of another kind still names the author as a
   reason but no longer outranks better fits by others. Without axes, or
   for a candidate with no vector, the points are given in full. Series
   completion keeps its own points. A narrator credit of "Full Cast" names
   nobody, so it is never a liked narrator.
4. **Genres** the person likes, read from the candidate's own genres
   (`genre_match` in `bookclerk-discover`). The genres of the seed the
   store was asked about count only for a candidate whose store gave none,
   and then at a third of the weight: a store finds candidates from a seed,
   but that does not make them the seed's genre. Each genre is worth up
   to 3 points, saturating with how much the person likes it as a liked
   author does, and the candidate gets the **mean** over all its genres,
   each counted once however often the store's genre ladders repeat it. A
   genre the person does not read counts as nothing, so a label nearly
   every book carries ("Literature & Fiction") adds little to a book
   whose other genres are strange to the taste. With a taste profile the
   points follow the candidate's fit, as those of a liked author do: none
   at a fit of 0.25 or less.
5. Embedding similarity to finished / highly rated / recently listened works
   (see [Scoring similarity](#scoring-similarity))
6. Wishlist boost (`wish_count × 40` on the shared queue / Discover merge)
7. Purchase hints resolved at view time (see below)

### Dramatisations

A dramatisation is a full-cast production sold beside the plain narration
of the same book. Some people avoid them, so the ranking learns from the
library how the taste takes to them; there is nothing to set.

**Which editions are one.** An edition typed `dramatisation` is. Several
stores type every audiobook as a narration, so an edition is one too when
its title or subtitle says so ("Dramatized Adaptation", "Audio Drama",
"An Audible Original Drama") or its narrators are credited as a full cast
(`names_dramatisation` and `credits_full_cast` in `bookclerk-resolve`).
Held books and candidates are told apart by the same rules.

**What the taste says.** `HeldDramatisations` in `bookclerk-discover`
counts the taste's books and how many are dramatisations. A person's taste
counts the recordings on their own store accounts, not another patron's. A book someone
bought, played, finished or rated counts 1. One that only came with a
membership counts 0.1, since adding it is a click. The share is taken
with one dramatisation added, so a small library hardly moves it.

| Share of dramatisations | Effect on a dramatisation |
| --- | --- |
| 10% or more | None: it ranks like any other edition. |
| Under 10% | Its score, and its points on the similar and wish shelves, are multiplied by a weight that falls evenly from 1 to 0.25 at none. |
| 5% or less | The taste passes dramatisations over: it is also on no "Similar to your books and wishes", "Because you like", "Popular in" or store shelf, nor among the Top picks (`passed_over` in `recommend.rs`). |

A dramatisation that goes on with a series held dramatised keeps its full
score, so **Finish these series** still shows it. One from a series or
person the subject follows keeps its score and its place on every shelf.

A work has one card. When both its narration and its dramatisation are
candidates and the taste passes dramatisations over, or its series is held
as narrated, the narration owns the card whatever the two score
(`Recommendation::yields`).

### Languages, ownership and shelves

Before scoring, a candidate in a language the reader does not listen in is
dropped (`retain_reader_languages` in `bookclerk-discover`). When the
person chose a **Preferred language** in Preferences (`discover_language`),
that language is the only one, and **All languages** (`__all__`) drops
nothing. With the browser default (`null`), the reader's languages
(`reader_languages`) come from the taste books (the subject's own,
with the household's blended in while those are few). A language counts when:

- the reader finished a book in it, or rated one three stars or more (a
  blended household book does not count here, since someone else did);
- or at least a tenth of the books with a known language are in it, among the
  reader's own or among all the taste books at their weights;
- or it is the language most of the taste is in.

So one edition nobody started, such as a title included with a subscription,
does not open the shelves to its language. When no taste book has a language,
the default preferred language (`en`) is used; the server does not know the
browser's language when it ranks. Open wishes stay whatever their language.

A stored taste keeps the languages. A new choice moves the person's
[input revision](#input-revisions), so the next ranking builds the taste
again. The web app reads the feed as soon as the choice is saved, as
**Refresh** does: the ranking it started replaces the rows on screen when it
lands, also when that read failed and was tried again.
Titles fetched before are filtered again; stores are not asked in a language.
The genres' [pooled titles](#edges-from-the-pool) in a newly chosen language
come with the next fetch.

A candidate whose store gave no language, or one `normalize_language` does not
recognize, stays, as in catalog search, so a store's related titles should carry their language.
Libro.fm's search and related lists leave it out (they often hold a seed's
translations), so its plugin reads each related title from
`explore/audiobook_details`, which gives the language, the list price and
whether the title is for sale, and leaves out one that is not. Editions in two different languages are different
expressions, so they are never merged into one candidate, and dropping one
language never drops the other edition with it.

Whether a wished title is already owned is decided by the library's
resolver (`LibraryStore::owned_work_for`), the same way a scanned listing
finds its work: shared identifiers, then the work's identifiers, then the
work-level title-and-author match. A wish whose work no library title
resolves to stays on the queue, so *Dune Messiah* is not hidden by an owned
*Dune*. A wish that names a [recording track](#recording-tracks) is owned
only when the library holds that work in that track, so a held narration
leaves a wish for the dramatisation on the queue. Storefront candidates are dropped by owned ASIN, ISBN and product
id, and then by work: a candidate read from the shared listing pool uses
the work its listing resolved into, a live store hit is resolved the same
way (`LibraryStore::work_for`), and one whose work has a library title is
dropped when the feed is ranked. Another store's edition of an owned book
(a different ASIN, ISBN or narrator) therefore never reaches a shelf, such
as **Because you wishlisted**, while a sequel stays.
A dramatisation titled "… [Dramatized Adaptation]" is dropped the same
way when the library holds the book it adapts: the resolver places it in a
work of its own, so that book is looked up by the title without the note.

Shelves are then built from the ranked list in page order: the wishlist
first, then the series shelves, the person's own wishes, similar taste,
authors, narrators, genres, starter genres, one shelf per store
[feed](#store-feed-shelves) (in the feed's own list order), then one
**Picked for you on {Store}** shelf per store. Each stored shelf keeps up to
200 titles (`SHELF_DEPTH`) for See all, and the page shows the first 20 of
each as a row. The **first six titles of each shelf** (`FIRST_SCREEN`)
are ones no earlier shelf put in its first six (a store feed shelf, which
keeps its list's order, is the exception), so the top of the page
rarely repeats a title; past that a title may also sit on another shelf. A
shelf with fewer than six titles no earlier shelf opened with holds only
those. A shelf needs **eight titles** (`MIN_ROW_ITEMS`) to be stored,
except the wishlist, finish-series and keep-listening shelves, which need
one, and the Top picks fallback, stored only when no other shelf is and
then however short, so a small new library still sees its picks. A
title that only a [browsed genre](#precomputed-shelves) brought in, with a measured fit of 0.25
or less and no liked author, narrator, series or follow behind it, is
**off taste** (`off_taste` in `recommend.rs`): it is on no "Popular in",
"Because you like", "If you like" or store shelf nor among the Top picks,
and only a store feed that lists it shows it. A title
whose fit is not known yet is off taste only when the
[pool](#edges-from-the-pool) alone brought it for the genre, whoever
wrote or reads it. A **children's
title** is off taste, with no fit at all, when children's books are less
than a tenth of the taste's books by weight (`CHILDRENS_MIN_SHARE`) and the
person does not follow its series or author (a followed narrator does not
count, whichever recording the follow brought): one or two children's books in
a large library form a small interest that every children's book is close
to. The rows about a series or an author the person has still show it, so a
children's series they started stays on **Finish these series**.
A title is for children when its store files it under the `children`
audience of the genre vocabulary and under no adult department as well, so
*The Fellowship of the Ring* is not (`readership_of`); one store's answer
counts for every listing of the work.
No title is off taste
while the taste's interests hold fewer than five works, since the starter
genres are there to widen such a taste. A
[dramatisation](#dramatisations) is kept off these shelves too for someone
who passes those over. The store shelves hold every other
title that is not wished, each under the
store where it costs the person least (member price on stores they have an
account with, list price elsewhere, its own store when no price is known
on the card). A wished title shows on the wishlist shelf alone (every wish
shows, however many share a series, up to the shelf's 200; wishes past
that show on no shelf). A shelf that is not about series
keeps at most **two titles of one series**, so a long series cannot crowd
the others out; the two series shelves and the wishlist instead rotate
between series, so their first cards show several series rather than one
in a row.

For a patron with a scope, the read drops the cards outside it and then
hands the first six places of each shelf out again in page order, by the
same rule, so a scoped page does not repeat titles at the top either.

Headings are kept from one ranking to the next. The ranking reads the
shelf ids of the feed it replaces: an author, narrator, genre or wish
whose shelf was shown keeps it while it stays among the first ten
(`HEADING_POOL`), unless the name that would take its place weighs at
least 1.25 times as much (`HEADING_MARGIN`). So a small change in taste
does not swap the rows' headings. A wish can only keep its shelf while
it is one of the four newest wishes asked of the stores
(`WISHLIST_SEED_LIMIT`), since only those bring titles for its row. The CLI's `discover recommend` still
partitions, as before: each title lands on one shelf, except that a store
feed shelf keeps the titles on its list that earlier shelves took.

## Wishlist (no approval flow)

There is **no triage / approve / reject** path. An item stays in the **global
queue** while at least one user has it open on their personal wishlist and the
title is **not** in the household library.

- Personal wishlist: `GET`/`POST` `/api/wishlist`, `DELETE /api/wishlist/{uuid}`
  (un-wishlist = cancel own row only)
- CLI: `bookclerk discover wishlist add|list|remove`
- Global queue: `GET /api/request-queue` — shared order using **overall /
  operator** taste (not per-portal personalization) plus a heavy wish-count
  weight. Each row includes `wishers` (tiny profile pictures: upload /
  Gravatar / SSO / monogram) for the people who have the title open. Discover's
  `requests` shelf (the first row) carries the same `wishers` / `wish_count` fields.
  The route only reads a stored ranking; see [Request queue](#request-queue).
- Identity merge: a wish is resolved to a library work when it is created
  and stores the `work_id`. A wish that names a store edition the shared
  pool already lists is for the work that listing resolved to; once the
  stores have answered (see [Batched intake](#batched-intake)) it moves to
  the work of the first edition they placed, or is cancelled in favour of
  the wisher's earlier open wish for that work in the same track; otherwise its own title, authors and
  identifiers find the work (`LibraryStore::work_for_wish`, the same
  resolution a scanned listing gets); wishes with the same work and the
  same [recording track](#recording-tracks) are one queue entry, and
  Discover treats such an entry as owned when the library holds that work
  in that track. The entry (`GET /api/request-queue`) carries that
  `work_id`, its `recording` and its `entry_key`, and the Wishlist and
  Discover pages match the viewer's own wish on the work and recording
  before the bibliographic key, since the entry keeps only one wisher's key.
  Wishes the library could not place fall back to canonical ISBN-10↔13 when
  present, else ASIN, else soft title+author; ASIN-keyed and ISBN-keyed rows
  for the same work are merged (ISBN is **not** universal across Chirp / GA /
  Audible public search)
- **Per-source snapshots:** `POST /api/wishlist` saves the wish with the
  card's own editions, text and prices in `title_request_sources` (one row
  per `source` + `product_id`) and answers `202` at once; the stores are
  asked later, in a batch (see [Batched intake](#batched-intake)). Each row
  names its pooled listing in `listing_id` when the store answered. The
  pool holds only what stores reported: the text and prices the browser
  sends stay on the wish's own rows, so one person's wish never changes
  what anyone else's Discover shows. `GET /api/wishlist` / request-queue merge those rows for the richest
  blurb and multi-store Where-to-buy links (legacy thin rows still fall back to
  provider title-meta). Title detail loads Audible reviews via paginated
  `POST /api/discover/title-reviews` (`sort_by=MostHelpful|MostRecent`,
  infinite scroll seeds helpful then continues recent); title-meta carries
  ratings/counts only. Every answer names its language as a code (`en`,
  not `english`) and resolves its genre text to the library's genre
  vocabulary in `genre_concepts`, as a library work's details list them,
  so a store record shows the same genres everywhere. **Covers follow
  one rule:** when the query's store editions name listings the library
  stores, a cover the library already has for them (the edition's own, its
  listings', then its work's) is the answer's cover; otherwise a cover the
  lookup found is kept on those listings (and their editions) that have
  none, so the Library's rows and later lookups use it without asking
  again. A found cover is kept only on a listing whose product id is an
  ASIN or ISBN of the record the cover came from, not one a storefront
  record filled in later. When the provider record is missing or sparse,
  title-meta gap-fills from storefront `catalog_detail` (narrator, runtime,
  description, publisher, genres, abridged): the request carries the title's
  `store_editions` (at most 16), and the host asks each listing store that
  declares `catalog.detailByProductId` (Audible, Chirp, Libro.fm, GraphicAudio, LibriVox) for its own
  product (two at most), then the stores that declare `catalog.detailByIsbn`
  (Libro.fm) for the ISBN, three lookups and 3.5 s at most. No plugin id is
  named. The server caches each answer under the set of deployed metadata
  providers, so deploying or removing one asks again rather than serving
  what the old set answered. `POST /api/discover/title-meta/batch` answers every title within
  6 s: a title still being looked up then answers with what it has and is
  flagged in the response's `incomplete` list, so the page shows it but
  does not cache it, and the log names the lookup it was waiting on. An
  answer is cached six hours (a miss included) only when it settled: every
  metadata provider answered, and every planned store answered or the first
  one had a record. After a provider or store error, a store fill that ran
  out of time, or a failed rating fetch, the answer is still shown but kept
  only one minute and flagged `incomplete` too, so a transient failure is
  retried soon without asking a failing store more than once a minute per
  title. After multi-store
  search ranks a page, Discover asks the same stores to fill lean rows, by
  ISBN or by their own product id (bounded timeout), so list cards get
  genres/runtime without N+1 product fetches inside each store’s
  `search_catalog`. See
  [Catalog search capabilities](../plugins/abi.md#catalog-search-capabilities).
- **Samples.** A book page's **Sample** control plays a short preview that
  never counts as listening, and is shown only when there is one to play.
  When the page opens it sends `POST /api/discover/title-sample` the
  title-meta body plus the held `edition_id`, if any. When the caller may
  hear that edition and this node reaches its audio, the answer is its
  `edition_sample_path` (`GET /api/library/editions/{id}/sample`, cut from
  the file) and no store is asked. Otherwise the route asks the same
  stores in the same order for a catalog record with a `sampleUrl` (10 s
  at most) and answers a same-origin `/api/samples/{token}` path as
  `sample_path`. With no confined media worker, or no source, it answers
  neither and the page shows no control. If an edition sample fails to
  play, the control asks again without the edition for a store's. The
  first store's sample, or every store answering that it has none, is
  cached six hours; after a timeout, a store error or a URL the daemon
  cannot sign nothing is cached, so the next visit asks again. See
  [Book samples](../adr/book-samples.md).

Multi-region storefronts are deferred (US default for now).

### Batched intake

A wish answers as fast as a database write, and the store calls it needs
run later in one job with every other wish made meanwhile:

1. `POST /api/wishlist` reads only the shared pool. A wish that joins a
   request-queue entry is for that entry's work and edition (see
   [Joining an entry](#joining-an-entry)). Any other wish naming an
   edition the pool lists is for that listing's work; otherwise its own
   title, authors and identifiers find the work, with no store call. The
   route saves the wish and the card's store rows, appends one
   `catalog_intake` item carrying the wish's body, and answers `202`. A
   body wider than a database cell is queued without its synopsis, note,
   subtitle and price snapshot (already on the wish's rows; the editions
   only those prices named stay on the queued item), then without
   its genres and publisher; one still too wide is saved without lookups.
2. It admits the library's one `intake_drain` job, claimable two seconds
   later. The job's dedup key covers waiting and running jobs, so a burst
   of wishes folds into one job, and a running job reads the intake again
   until it finds nothing.
3. The job takes the waiting items 64 at a time, oldest first, four wishes
   at once; a wish queued twice is looked up once, with its newest body. For each it resolves live prices and further stores (purchase
   hints) while it asks each store about every edition the wish names
   (`catalog_detail`), then asks about editions only the prices found. The
   stores' answers go to the [shared listing pool](#shared-listing-pool),
   with any member price a hint quoted. One wish's lookups share a 20 s
   deadline; a store that is not deployed, fails or does not answer in
   time only leaves fewer rows.
4. It points the wish at the work of the first edition the stores placed,
   or cancels it in favour of the wisher's earlier open wish for that
   work, one wish at a time so two that converge on a work fold into one.
   A wish that joined a queue entry stays where the entry put it;
   the store rows of a cancelled wish move to the wish it folded into. A
   fold is one atomic batch: the wish is cancelled and a surviving wish
   for any recording takes its track together, or neither changes.
5. It writes the store rows it found to the wish that stands (the
   survivor of a fold) and publishes `wishlist_updated`, so the wishlist
   and Discover read the new sources and prices. A wish removed or closed
   meanwhile is skipped. A wish the person changed after the job read it
   (naming a track, say) is left as they made it, and the rows found for
   the earlier choice are dropped.

Every item the job takes is removed, whether its stores answered or not. A
cancelled job stops before its next item and leaves the rest for the next
drain, and the scheduler admits a drain every five minutes while items are
waiting, so a drain missed by a restart still runs. The items are
transient: a database migration does not copy them.

### Catalog fill

Series pages and people's pages list every book the stores sell, so the
pool must hold more than the books someone searched for. The
`catalog_fill` job lists the series and people of the books the library
holds or wishes for, through each store that can list them (see
[Series and people listings](../plugins/abi.md#series-and-people-listings)):

1. **What is wanted.** A held or wished book makes one `store_entities`
   row for each store id of its series and of its authors and narrators
   (the ids a store reported on `SeriesEntry.storeSeriesId` and
   `Credit.storeContributorId`; see
   [Series and contributor identity](../adr/entity-identity.md)). Discover's
   event consumer does this when a holding is added (`holding_added`) or a
   wish opens (`wishlist_added`), and the scheduler does it for every
   held and wished book once a week, and every six hours for the books
   held since its last check (a scan writes store ids after the holding,
   so its event can arrive before them). A row that exists stays as it is.
   A [follow](#follows) wants the followed series' or person's own store
   ids when it is made, and the weekly pass wants them again (a
   `wanted_at` after the `filled_at` of the last listing) once their
   listing is more than seven days old, so a followed series is
   listed four times as often as the rest.
2. **One lane per store.** Each store has one `catalog_fill` job at a
   time, whichever instance runs it: its dedup key is the store's plugin
   key, so the store's daily call count has one writer, and it is pinned
   to a node that runs the instance that queued it. An event queues it a
   minute later, so the holdings of one scan fold into one job, and every
   six hours the scheduler queues it for each local store with due ids.
3. **Listing.** The job takes the store's due ids, oldest wanted first: an
   id never listed, wanted again since its last listing, or listed more
   than 30 days ago. It lists each one in
   pages of 50, at most 10 pages, one id at a time with a second between
   them. A fill the library queued itself runs at priority -5, and after
   each id it parks while a job of higher priority waits, then goes on
   where it stopped: on a server with one network worker, the shelves of a
   person who just connected an account come first. A series or person
   page someone opens raises a fill already queued to priority 0. Every
   book listed is recorded in the [shared listing
   pool](#shared-listing-pool), placed in its series and under its people
   by the store's own ids. The store's first page gives the row its
   profile (name, blurb or biography, image, store page and book count)
   and its `filled_at`; text wider than the database's cells is cut to
   fit, and a link too wide is dropped. A page without the text or the
   image keeps the ones the store gave before, unless the store no longer
   finds the id. An id starts only while the store has calls
   enough left today to list it whole (10, or the whole cap when that is
   less); a listing the cap still cuts short stays due and is listed
   whole another day, unless the cap is below 10, when what it reached is
   the listing.
4. **Daily cap.** Calls are counted per store and UTC day in
   `catalog_fill_calls`; the job stops when the store has made
   `discovery.catalog_fill_daily_calls` calls today (500 by default; 0
   turns catalog fill off). It also stops when the store asks to slow
   down, after 200 ids, and after 50 it could not list; the next
   six-hourly check continues. An id the store fails on or does not list
   stays due, and is not tried twice in one run, parked or not; it also moves to the back of the queue, so ids that keep failing
   never hold up the ones behind them. A failed listing counts every call
   it made.

5. **Related lists.** A store that declares `relatedListing` also gets
   one `related` row for each of its own listings of a held or wished
   book. The job asks for that listing's related list with one expand
   call (a seed that names only the product id and, as its source, the
   store's alias, as Discover's own seeds do; at most 24 books), pools
   the books it returns and records them, in the store's order, in
   `listing_relations` (`kind` `related`). A new answer replaces the
   listing's earlier list; an empty answer, one that names only the
   listing itself, or one the pool could not take whole (a title it
   could not resolve this time; the target stays due) keeps it. A call
   that fails (the guest timed out or errored) is not an empty answer:
   the target stays due, and a store's "slow down" pauses the pass as it
   does for any other row. The list
   is read again after 30 days, like a series or a person. A `related`
   row whose listing left the pool, or that no one holds or wishes for
   any more, costs no call: the row is dropped, and a later holding or
   wish queues it again, due at once. Discover answers its seeds from
   these lists ([Edges from the pool](#edges-from-the-pool)).

`store_entities`, `catalog_fill_calls` and `listing_relations` are
derived: a database migration does not copy them, and the fill lists the
stores again.

### Book pages

Every book has a page in the web app: `/books/{work_id}` for a work the
library knows, and `/books/{store}/{product_id}` for a recording a store
lists. The second kind keeps its address and the recording's own details
when the library holds another edition of the book, and adds the library's
record: Play, the patron's state and tags. Like a series page, `?from=library` keeps the
Library current in the navigation.

- **What the page reads.** A held work is `GET /api/library/works/{id}`. For
  the rest, `GET /api/works/{work_id}/card` and
  `GET /api/store-books/{store}/{product_id}` answer whether the library
  holds the book, with its store card. The second also says whether the
  library holds that kind of recording (`recording_held`, by the rule that
  meets a wish), so a dramatised edition can be wished for while only the
  narration is held. A stored listing
  answers first; only a listing nothing has stored asks its store, and the
  store's answer then joins the [shared listing pool](#shared-listing-pool),
  which gives the book a work and its authors, narrators and series their
  pages. An answer the caller's scope refuses is not stored. A book
  outside the caller's scope is not found, like an unknown one.
- **Free titles.** A store that declares `catalog.openTitles` (LibriVox)
  gives its books away with no sign-in. For an edition of one, the page
  offers **Add to library**, which is `POST /api/store-books/take`. The
  host reads the title from the store again, holds it for free through the
  patron's own account there, which it makes the first time, and queues its
  acquire as a download the patron asked for. It needs the
  `link_accounts` member control and follows the caller's scope. The store
  list (`GET /api/portal/sources`) says which stores are open
  (`open_titles`). See [Open stores](../plugins/abi.md#open-stores).
- **Combined ratings.** `POST /api/discover/title-ratings` takes the
  title-meta body and answers one rating for each source: Audible by ASIN,
  every listing store, and the metadata providers by ASIN and ISBN, asked
  together for at most 6 s each, so a slow one is missing without holding up
  the others. A source counts only when it says how many
  people rated, because the page weighs each by that number. An answer is
  cached six hours, or one minute when a source failed.
- **Patrons' reviews.** `GET /api/works/{work_id}/reviews` lists what other
  patrons wrote, the newest first, with the stars they gave, and the mean
  of a score at least three of them gave. The library's `reviews` switch
  and each patron's own choice are checked first: the answer is empty when
  the library shows none (`enabled`) or the caller hides theirs
  (`sharing`), and leaves out who hides theirs (see [Sharing
  reviews](../server/playback.md#sharing-reviews)). A rating without a written review, and shelves, dates and
  tags, are never shared. A work outside the caller's scope reads as one
  nobody reviewed.

### Series and person pages

Every series and person has a page in the web app, at `/series/{id}` and
`/people/{id}`, with `{id}` the library's own `series` or `contributors` id
([Series and contributor identity](../adr/entity-identity.md)). A person has
one page for everything they do ([ADR](../adr/person-pages.md)); the
addresses `/authors/{id}` and `/narrators/{id}` still open it. One page serves Discover and the
Library; opened from the Library (`?from=library`) it keeps the Library
current in the navigation. A page never waits on a store: it reads what is
stored. Once it shows, each store card that comes near the screen asks every
store for its price, as a shelf's card does (see [Store links and
pricing](#store-links-and-pricing)), so the card names the lowest price even
when the pool knows a listing at one store only.

- **Routes.** `GET /api/series/{id}` and `GET /api/contributors/{id}`. An id a merge retired
  reads the page of the series or person it merged into
  (`entity_merges`). `GET /api/works/{work_id}/entities` gives a work's
  series, authors and narrators with their ids, so a book's page links
  each name to its page, also where a store spells it with other
  punctuation, accents or middle initials. A book opened from a store
  search has names with pages once its store's answer is in the pool (see
  [Book pages](#book-pages)); a name pressed before that waits for it. A
  name still without a page, as when the store did not answer, keeps its
  catalog search. A person's page links that search too, since it lists
  only the books known here and few stores list a person's books whole.
- **Books.** A series page lists its entries in reading order
  (`series_entries.sort_position`, then the rest); a person page lists the
  works they are credited on as an author, a podcast's host or a narrator,
  on the work, a recording or an edition. A work the library holds shows as the Library lists it. Every
  other work shows as a store card from the [shared listing
  pool](#shared-listing-pool): every listing of every recording of the
  work, merged into one card as Discover's shelves merge them, priced by
  each listing's current `non_member` offer (one older than a day is left
  off). A work with neither is left out.
- **What a person did.** `works` names, for each work of a person page, what
  they did in it (`roles`: `author`, `narrator` or both) and the
  [formats](../adr/work-formats.md) the library or a store has it in. The web
  app sorts the works by it into **Books** (what they wrote), **Reads** (what
  they only read), **Comics** and **Podcasts**, and names a group only when
  there is more than one. A book they wrote and read themselves is one of
  their books. Tabs above the works keep to one format, in the address as
  `?format=`; there are none with a single format.
- **Tracks.** A series whose books are sold as more than one kind of
  recording, such as a narration and a full-cast dramatisation, is split
  into [recording tracks](#recording-tracks). The page answers every
  track in `tracks` (its key, recording, books and held books) and
  shows one, named in `track`: the one `?track=` names, else the track
  the library holds most of, then the one with the most entries, then
  narration. A work is held on a track only when a holding of that
  track's recording is; its card lists only that track's listings. A
  recording with no language joins the tracks of its kind that have
  one, and a recording neither held nor listed is left out. The web
  app shows the tracks as tabs when there is more than one.
- **Languages of a series.** A `series_entries` row names the language of
  the listings that carry it (empty when they name none). A series lists a
  work only in the recordings of its entry's languages, and a work shows
  only the series of the recordings the library holds of it: a publisher's
  series of Spanish editions is not the English original's. Of a work the
  library does not hold, a person page and a work's own page leave out the
  series of other languages when it is sold in one the caller reads.
- **Counts.** `held` and `books` count books, not entries, in the shown
  track, and [the library's statistics](../guide/stats.md#library) list
  series to finish by the same count (`SeriesBooks::count`), those that lack
  the fewest books first. Entries at one place whose titles, subtitles
  included, name one book are one book, unless their authors are known and
  differ. A work has the titles of all its recordings, of every edition of
  them and of every store's listing, and none may name another book. A held
  copy whose title fits several books there counts for one of them, and only
  when none is held otherwise. A box set (a place such as
  `1-3`, or a title that says so) is none; one the library holds counts for
  the books at the places it names, also where no store sells the book on its
  own, but not for a story between two of them (`1.5` in `1-2`). Where
  several books stand at one place it counts for one of them, and only when
  none is held otherwise. Sets are counted only in a series sold no other way: once for all copies that name
  the same places, or the same title without places, and not at all when the
  held sets contain them. A book whose every edition comes out later counts
  once it is held. A patron's count leaves out what their scope hides.
- **Rows.** A series page counts its held books against the books it has,
  names its authors, and sums what the books it lacks cost, by the same
  count: a book inside a held box set is not missing. The currency is the
  one the most of them have a price in, then each adds its cheapest price in
  that currency from any store's copy, naming the store when every one is
  from one store (a book priced only in another currency, or not at all, is
  counted apart). Cards link and price under the storefront id
  the listing's plugin is registered as, as on Discover; a listing priced
  in minor units with no store text keeps its price. A person page names who
  reads what they wrote (`read_by`) and whom they read (`reads`), most works
  first and without themselves. Each group then lists the series of its books
  (as tiles, the ones the library holds most of first), the held books by
  title and the others newest first.
  Under the page, the [similar series and people](#similar-series-and-people)
  answer adds the genres and themes the books share, as buttons that keep
  only the books with one; until it comes, the page of someone who reads more
  than they write offers the top three genres of the books not held.
- **Languages.** A person page sets the books in languages the caller does
  not read apart: `other_languages` names their works, one group a
  language, most books first, and the web app lists each language under its
  own heading after the caller's books of the same group, closed until it is pressed unless the
  caller's own part is empty. The caller's languages come from
  the rule the shelves use (`bookclerk_discover::subject_languages`): the
  one chosen in Preferences (`__all__` groups nothing), else the ones in
  their stored taste, else the ones their books show. A held work is judged
  by its held recordings, a store card by the language it is sold in; a
  work with a recording in one of the caller's languages, or in no known
  one, is in no group. A work sold in several languages gets its card from
  the listings in the caller's, here and on the work's own store page, so a
  translation gives it neither title, cover nor price. A series stands with
  the first part of the page that lists one of its books, and its tile
  counts the books in that part's language.
- **One card a work.** A person page lists works, not recordings:
  `recordings` names each work's kinds of recording
  ([tracks](#recording-tracks)), how many there are of each, whether
  the library holds one and whether it is in a language the caller does not
  read. The web app writes them on the work's card, so another form of a work
  (an ebook is a `text` recording) adds words to a card and never a second
  card. A recording neither held nor listed by a store is left out. A
  translation the resolver could not tie to its original, as when only its
  translated title is known, is a work of its own.
- **Store text.** The description, image, store page and book count come
  from the fullest `store_entities` profile of the page's store ids. When
  none is listed, or the newest is more than seven days old, opening the
  page wants those ids listed again and queues the store's
  [catalog fill](#catalog-fill) at once; the stored text stays on the
  page until the fill replaces it. The answer says `filling`, and
  the page reads again when the caller's jobs change (and every 30
  seconds, since only staff see the jobs topic). A store without listing
  support, a fill turned off (`discovery.catalog_fill_daily_calls = 0`),
  or a store whose day's calls are too few to list one id whole queues
  nothing and leaves its ids as they are (a stale profile still shows),
  and the page doesn't say `filling`.
- **Scopes and prices.** A patron whose scope hides the series' or
  person's name gets a 404, as for a missing page, and so does one whose
  scope hides every book on it. A person is hidden when either an author or a
  narrator rule names them, in links and lists too, since both lead to one
  page. Held works outside the scope are left out
  entirely, and store cards are kept only when the scope admits them by
  their own metadata, as on Discover. A patron who may not see prices and
  store links gets cards without them, no missing sum and no store page.
  A work's names (`/api/works/{work_id}/entities`) read as three empty
  lists when the scope hides the work: a held work outside it, or an
  unheld one whose store card it refuses or that has no card.
- **Library browse.** `GET /api/library/series`, `/authors` and
  `/narrators` list the series and people of the held works inside the
  caller's scope (a person credited on the work, a recording or an
  edition), by name, with how many of those works each names and up
  to three of their covers, a page at a time (an opaque cursor; the
  `entity_browse_cursor` fuzz target checks its decoding). A cursor
  leaves out a name key too long for a token, and the next page reads it
  again from the row; a page can come back empty while more follow, and
  the grid keeps reading. The Library's
  **Series**, **Authors** and **Narrators** views show them as tiles. Someone
  who writes and reads is in both lists, and both open their one page.

### Biographies and pictures

A person page shows who the person is: a biography and a
picture, each from the first source that has one, with its credit.

1. The biography this library wrote (`person_biographies`), if it wrote
   one.
2. What a store says ([store text](#series-and-person-pages)):
   Audible, for an author. Its page is linked only for a patron who may
   see store links. Audible lists some authors under two ids and keeps the
   biography and photo with one of them. When the id a book names has
   neither, the Audible plugin reads the author's other id: the same name on
   a book of a series that both ids are credited in.
3. What the metadata providers answered `MetadataProvider.person` with
   (`person_profiles`), in plugin key order: `audnexus` for authors,
   `wikipedia` for both.

The answer is the page's `about`: `biography.source` and `picture.source`
name the plugin, the publisher, the page, the licence and who made the
picture. A client shows them beside the text and the picture, since free
licences ask for it. A biography this library wrote has no source. The
**Authors** and **Narrators** lists carry the same picture as
`picture_path`.

The providers are asked in the background:

- **When.** Opening a person's page asks for a lookup when they are due
  and answers `about.filling` until it is done. A sweep every 30 minutes
  admits a `person_lookup` job while anyone credited as an author, host
  or narrator on a held work is due. A person is due with each provider
  on its own: when it was never asked about them, when its answer is 30
  days old, or when its last failure's backoff has passed (5 minutes,
  doubling per failure, up to a day). So a provider turned on later is
  asked about everyone, and only the providers a person is due with are
  asked.
- **Where.** A job asks the providers of the node that admitted it, and
  runs there. Nodes with different providers each ask their own and leave
  what the others said alone.
- **What is asked.** Each provider gets the name, the roles, the ids
  stores and catalogs gave the person, and the ISBNs, ASINs and Open
  Library ids of up to 12 of their books, held ones first. The languages
  are the ones of those books, the most common first, then English. A
  provider finds the person by id or through a book, and says nothing
  when it cannot tell two people apart.
- **What is kept.** One biography (in the most preferred language) and
  one picture per provider. A provider that fails keeps what it said
  before. What a provider said goes a month after it came due and nobody
  asked, such as once its plugin is turned off. A picture is kept as its address and shown through the cover
  cache, like a book's cover.
- **Pace.** A job asks about at most 120 people, 8 at a time, and stops
  when a provider asks to be called less often or a whole batch fails.

`PUT /api/contributors/{id}/biography` writes this library's own
biography and `DELETE` removes it, for the operator, an Owner, or an
Administrator with the **Fix the catalog** switch (`about.editable` says
whether the caller is one). When two people merge, the text stays with
the one that is left.

### Similar series and people

`GET /api/series/{id}/similar` and `GET /api/contributors/{id}/similar`
answer what a page's books are known for and which series, authors or
narrators are most like it. A person is compared with others in the role more
of their works name them in, an author when both have as many; the answer
names it in `role`. They take longer than the
page, so a client asks for them once the page is shown.

A series or person points where its books point: the mean of the books'
vectors in the [space being read](#which-space-serves), each first at
length 1 and with the mean of the library's own books taken out (from 20
books on). Without that step every pair looks alike, because all books
are: on the 441 books of the [taste evaluation](taste-evaluation.md), a
history writer stands at 0.43 from an epic fantasy one before it and at
about 0 after it, while two fantasy writers stand at 0.53. Two are alike
from 0.2 on (`LEAST_ALIKE`), or from 0.65 on in a library of fewer than 20
books, where nothing is taken out. A page with more than 200 books is
measured, and known for its genres and themes, by 200 of them, the
library's own first.

1. **Who to measure.** The 16 whose books come nearest among the 300 books
   of the library nearest to the page's mean, and the 16 that come first
   among up to 200 store books: those a store
   [relates](#edges-from-the-pool) to the page's own, then, when these are
   fewer than 40, the most rated of the page's first genre at the stores,
   in the marketplaces and in the languages its own books are sold in. No
   store is asked.
2. **What is left out.** The page's own series or person, one that shares
   half of its books or more with the page (a second listing of a series, a
   co-author), `Full Cast`, and whatever the caller's scope hides, by name
   or book by book. The scope is applied before anything is measured
   and before the limits above and below are, to the library's mean too, so
   a hidden book moves no order and takes no other book's place.
3. **How alike.** Each is measured by up to 30 of its books. A library book
   is read by its own vector, a store book by that of the text Discover
   embeds it from. A store book never embedded has none: when that leaves
   someone without a single vector, one of their books is embedded in the
   background (24 at most for one answer), and a later read counts it
   if the model made its vector.
   `pending` is true while the model works on them, and when it is too busy
   to start, so that asking again may start it. It is false when nothing will
   come: no model of this space is here, or it failed within the last
   minute, when it is left alone. The books then stay out of the list.

The closest 12 are listed, each with how many of its books the caller may
see and how many the library holds, its average
[taste match](#the-taste-match), up to five covers, and `shared`: up to
three genres and themes both are known for. A series names its authors, a
person has the picture a store gave.

**Known for** (`known_for`) needs no model. A genre or theme is a concept of
the [genre vocabulary](#precomputed-shelves), with the id the Library's
`genre` filter takes. A genre is listed when a third of the page's books
with a genre carry it or one below it, a theme when a quarter do, and at
least two books when there are more than one; those that 200 other books of
the library lack come first, and a genre gives way to a narrower one that
half of its books carry. Themes the vocabulary has no concept for are
phrases of the descriptions, found as [axis names](#taste-axes) are: in a
third of the books, clearly rarer elsewhere, and without a word of the
series' or person's name. They carry no id. Every one lists its works.

### Recording tracks

A work can be recorded more than once: narrated, dramatised by a full
cast, abridged, or in another language. A **track** is one such kind of
recording: its expression kind (`narration`, `dramatisation`,
`original_audio`, `text` or `graphic`), whether it is abridged (unknown
counts as unabridged) and its language. Its key reads
`kind:full|abridged:language`, with `*` for no language, and is compared,
never parsed (`bookclerk_library::RecordingTrack`). A stored language of
`*` counts as none, so two tracks never share a key.

- **Wishes.** A wish that names a store edition wants that edition's
  track, and only a holding of that track grants it: owning the narrated
  book leaves a wish for its dramatisation open. A wanted track with no
  language accepts any language. A wish with no edition, whose edition
  has no known kind, or whose edition no store lists (the catalog edition
  a wish typed in by title writes, assumed narrated) keeps the older
  rule: any recording of the work grants it.
- **Queue.** The request queue groups wishes by work and track. An
  entry's key (`entry_key`, `bookclerk_library::queue_entry_key`) is the
  work id for a wish with no track, else `{work_id}#{track key}`. A wish
  with no track joins its work's entry when every other wish for the
  work names the same track, and is its own entry when they name several.
  In that case each tracked entry carries `own_track_only`, set before
  the queue leaves out entries the library holds, so a client matching
  its own wishes never infers membership from the entries it was sent.
  Discover's wish cards carry the entry's `recording` and
  `own_track_only` the same way; a store card matches only a wish for
  its own edition or for any recording of its work. When two wishes for
  one work in different recordings make one card, the card keeps the
  other wish's uuid (`folded_request_uuids`), so the stored feed is
  ranked again once either wish's recording is in the library.
  A person keeps one open wish per work and track. A wish with no track
  and that person's wish for one track are the same wish: wishing for a
  track when a wish for any recording is open points that wish at the
  named edition, so it takes the track. That write applies only while
  the wish is open and still names what it was read with, so two
  requests naming different tracks don't overwrite each other: the loser
  becomes a wish of its own. When a wish's store lookups move it to
  another work or edition and the person already wishes for that work in
  the track (or for any recording), it folds into that wish, which takes
  its track. A new wish that names an ASIN or ISBN whose track the
  library does not know has no known track either. It joins only a wish
  whose edition names no track, never one for a named recording nor
  another wish whose edition is not placed yet. Intake later places it
  like any other wish: it folds into a wish for the same track or for
  any recording. An entry names the edition of its newest wish that names
  its track.
- **Discover.** Discover still never suggests another recording of a
  work the library holds; tracks change only what grants a wish. Catalog
  search shows every recording.

### Follows

A patron (or the operator) can follow a series or a person from its page,
to hear about new titles and, for a series, to keep wishing for its new
entries. Following a person covers everything they write, read or host, in
every format. Follows live in `patron_follows`, one row
per person and series or person, keyed by the Discover subject key
(`operator`, `user:{id}` or `portal:{id}`); a person keeps at most 500.

- **Routes.** `GET /api/follows` lists the caller's follows by kind and
  name, with ids a merge retired read as the series or person they merged
  into, leaving out those the caller's scope now hides by name (they can
  still be removed). `PUT /api/follows/{kind}/{id}` (`kind` is `series` or
  `person`) follows or changes a follow: `notify` (on by default) and,
  for a series, `wish_track`, a [track](#recording-tracks) key, which
  must be one of the series' tracks the caller can see something of
  (else 400). It answers 404 for an id the library doesn't know or the
  caller's scope hides, by name or every work of it, as the page does,
  and for one that is not 1 to 128 ASCII
  letters, digits, hyphens or underscores. A body with another key, a
  key written twice or a track key that is not 1 to 64 bytes of ASCII
  letters, digits, `:`, `-`, `_` and `*` is refused as a bad body (the
  `follow_request` fuzz target checks both bodies and the id). A follow made under an id that a merge has
  since retired is changed or removed through the survivor's id, and two
  follows a merge made one become one row, keeping the older row's time,
  check time and (unless the change sets it) notification choice. A
  change without a portal identity keeps the identity the follow wishes
  as. `DELETE` stops following. The series and person pages carry the
  caller's follow as `follow`; a page whose follows cannot be read
  answers 500 rather than showing the caller as not following.
- **Wishing for a series.** `POST /api/series/{id}/wish` (the body may be
  left out) wishes for the entries of the series the library lacks in one
  track (`track`, else the track the page opens on: the most held one the
  caller can see anything of; 400 when the track is not one of the
  series'), up to 100 new wishes, and follows the series with that track,
  keeping the follow's notification choice. An entry is wished for
  through its first store listing of the track; an entry that already
  has an open wish for that track is skipped and does not count toward
  the 100, so asking again wishes for the next ones (the page's
  **Wishlist the rest**). A `PUT` that starts a follow with a `wish_track`, or
  changes its track, does the same; one that keeps the track does not,
  so a wish the person dropped stays dropped. When those first wishes
  stop part way, the `PUT` answers 500 but the follow is saved and still
  owes them (`patron_follows.wish_backlog_since`): the same `PUT` again,
  or the next `follow_check`, makes the rest, leaving out an entry whose
  wish the person dropped since. Only entries the caller's
  scope admits are wished for, judged as the series page judges them.
- **New titles.** The library-wide `follow_check` job runs a minute
  after a follow changes and after a [catalog fill](#catalog-fill) pools
  books. A follow or fill made while a check runs queues one more check
  for when it ends, since the running one may have read the follows
  first. For each follow it reads the follow afresh (one removed since
  sends nothing; of rows a merge made one, the oldest decides, as the
  list shows it) and takes the followed works the library first learned
  of (`works.created_at`) after the follow was last checked and no later
  than the check's start, which is the time the follow then moves to, so
  a title arriving mid-check is left to the next one. Only works the
  follower's [scope](../adr/patron-scopes.md) admits count. A follower who
  is a user with notifications on gets, for those of them the library
  doesn't hold, one `follow_new_title` notification naming them ("New from
  {name}: {title}", or a count past one; text the message rules refuse,
  such as control characters, becomes spaces, and a heading or body past
  its byte limit is cut with an ellipsis), linked to the page and grouped
  per follow, routed as any patron notification is
  ([Notifications](../server/notifications.md)). A series follow with a
  track wishes for every new entry the library lacks in that track (one
  held only in another recording included), and for the new entries
  only, so an entry the person stopped wishing for is not wished for
  again; the wishes come before the notification. The follow is then
  marked checked (its time only moves forward), in the same write that
  stores the notification when there is one, so no title is named twice.
  A follow whose wish or
  notification fails is logged and keeps its time, the rest are still
  checked, and the job then fails so it is retried after a backoff; a
  notification that can never be accepted (its patron is gone) is
  logged and dropped. Two rows a merge made one are checked once. The operator and a portal identity without a user
  get no notification, as they have no patron inbox.
- **One notice across libraries.** For a follower whose
  [state follows them](../adr/person-state.md) to other libraries, a
  title counts as new only once it has been known for 10 minutes: the
  follow's time moves to 10 minutes before the check's start, and a check
  that left such titles waiting queues another for 10 minutes later.
  Before it reads that person's follows, the check applies the records
  waiting for them. A title a notice already named for the person, here
  or on another of their libraries (`person_notified_works`), is left
  out, and each title a notice names is recorded there and crosses to
  their other libraries as a notified record.
- **Discover.** A follow is a seed: each fetch adds the pool listings of
  the followed works the library doesn't hold (at most 80, from the
  stored pool, with no store call) as candidates of the stores that list
  them, and ranking lifts them (+2) under the `follows` category. A
  listing a call found too keeps the follow in its origin. Follows alone
  are no full answer from a store, so a store whose calls failed keeps
  its earlier candidates beside them, without their old follow parts:
  the follows are read afresh, and a stored part could name one removed
  since. A store this fetch does not ask (its share of calls is zero)
  keeps its candidates too, with their follow parts rewritten from the
  follows read afresh. They fill the **From what you follow** shelf, after **Finish
  these series**. A change of follow refetches only that person's
  shelves.

### Request queue

The shared queue is ranked by a job, not inside the page request. Ranking
reads the whole library and listening history, so doing it per request
held the Discover gate and slowed every Wishlist load as libraries grew.

1. A `discover_request_queue` job ranks every open entry against household
   taste. It stores one row per entry in `discover_request_queue`, keyed by
   the entry's `entry_key` (its work, and its [track](#recording-tracks)
   when the wishes name one): the taste score, up to six taste reasons and
   whether the library already holds the work in that track (an account or
   a branch holds a listing of one of its editions). It copies no title, cover or price:
   those stay with the wishes.
2. Discover's consumer (see [Taste events](#taste-events)) queues the job
   on every taste event but the follow events,
   after the same 30-second debounce. The queue is not personalized, so one
   job serves everyone, and its dedup key folds a burst of events into one
   pass.
3. `GET /api/request-queue` reads the open wishes, joins each entry with its
   stored row, and adds the wish-count boost and the wish reasons from the
   live counts. It hides entries the last pass found in the library. An
   entry wished since that pass shows straight away with no taste score,
   so its wish count alone places it.
4. When an entry has no stored row, or the ranking is older than a day, the
   read queues a pass and still answers with what it has. The day limit
   covers taste changes no event announces, such as a removed book.

#### Joining an entry

A wish made from a queue row, or from the page of a book opened from one,
sends the row's `work_id` and `recording` as `queue_entry` in
`POST /api/wishlist`. The row's text can't stand in for them: a wish a
follow made names a work and an edition but has no ASIN, ISBN or store
edition.

- The server looks the entry up among the open wishes, by work and
  recording compared field by field. The wish takes the entry's work and
  the edition of its newest wish that names one, so it is for the same
  recording as the row.
- The entry must be one the queue shows: it has an open wish, and the
  stored ranking does not hide it as already in the library. Everyone who
  may read the queue sees the same rows, so nothing more depends on the
  caller. Otherwise the wish is placed from its own text and identifiers,
  as a wish naming no entry is.
- The [drain](#batched-intake) still adds the stores' rows and prices to
  the wish, but leaves it on the entry's edition. A wish that joined a row
  for any recording stays on that row's work, and takes an edition only
  when a store places one the card names on that work.

The field only picks among rows the server read, and none of it is stored.
Its shape is a fuzzed boundary (`queue_entry_request` in
[Fuzzing](../contributing/fuzzing.md)).

> [!NOTE]
> Store titles and prices for the queue live in the shared store listing
> pool, not in this table.

## Configuration

```toml
[discovery]
storefront_candidates = true
storefront_seed_limit = 8
storefront_max_remote_calls = 32
# exclude_graphicaudio_series_sets = true  # opt-in; default keeps Magento series sets
listen_sync_interval_minutes = 60  # 0 disables daemon listening sync
recommend_limit = 20
pool_max_listings = 100000  # shared listing pool size budget (at least 1000)
catalog_fill_daily_calls = 500  # catalog fill calls per store per day (0 = off)
```

Listening sync fans out through `IntegrationRegistry` (every integration with
`supports_listening_sync`). Daemon honors `listen_sync_interval_minutes`; CLI
`discover sync-listening` and `POST /api/discover/sync-listening` do the same.

Shelf visibility is **per-user** (SQLite `user_preferences`, not TOML). Use
the Preferences dialog in the GUI header, or `GET` / `PATCH /api/preferences` with
`{ "disabled_shelves": ["feed", "genre"] }`. Empty list = all shelves on.
CLI `discover recommend` applies the operator prefs row: its hidden shelves
and its preferred language.

## Catalog search vs shelves

**Discover shelves** stay taste-ranked (library, listening, embeddings).

**Catalog search** (`GET /api/discover/search`) is a **non-personalized multi-store
browser**: one page per connected storefront in parallel, merge the hits of one
recording into one row, then server-side include/exclude filters and sort. By default results are hard-filtered
to the client language (`lang` / `language=`). Chirp catalog hits carry Chirp’s
`language` field (`English` / `Spanish` / …) plus `promotedTags` as genres, so
non-matching languages are dropped; unknown/missing language metadata (e.g.
sparse GraphicAudio rows) still passes. **All languages** (`all_languages=1`)
disables the hard filter
(soft prefer remains a weak tie-break).

A row is one recording, never one title. Two stores' hits share a row when
they share an ISBN or ASIN, or when the shared listing pool resolved both
store products into the same expression (`LibraryStore::listing_expressions`).

Stores rarely share a record number, so hits that share none of those still
share a row when all of these hold (`same_recording_by_runtime` in
`bookclerk-discover`). This also joins one store's two products of one
recording, which happens when two distributors deliver it: Chirp lists Cyril
Taylor-Carr's *Aleister Crowley* from both Icon Audio Arts and Author's
Republic, 2 seconds apart, and search shows one row.

1. Both report a runtime, and the runtimes differ by at most 1 minute
   (stores round a recording's length differently, by less than a minute).
2. They name the same work: the resolver's work key matches. It reads the
   cleaned title without a trailing edition marker (`First Family - Abridged`
   and `First Family (Abridged)` both key as `First Family`) and the authors.
3. They credit the same, non-empty set of narrators.
4. Nothing tells them apart: no two different ISBNs or ASINs, no abridged
   against unabridged, no two different languages, and no two different
   expressions in the pool. For two products of one store, no two different
   subtitles either (stores word subtitles differently, so this is not
   checked across stores).

Title and authors alone never merge hits. A narration and a dramatisation of one book, or an
unabridged and an abridged recording, stay separate rows with their own
cover, narrators and price. Each merged row keeps every store's edition, so
every store's price is still offered, and a field one store left out (a
runtime, a series) is filled from another store's hit. Each store listing
names one publisher, and stores disagree (Audible lists *First Family* under
Grand Central Publishing, Chirp and Libro.fm under Hachette Audio), so a
merged row shows the publisher most of its listings name, ignoring case; on
a tie the first one stays.

> [!NOTE]
> David Baldacci's *First Family*, read by Ron McLarty, is the reference
> case: Audible, Chirp and Libro.fm each list an unabridged (871 minutes)
> and an abridged (370 minutes) recording, and search shows two rows.

Search is a store browser, so unlike the shelves it keeps books the library
already holds and marks them instead (`in_library` on each hit, filled by
`join_search_library_copies` when a page is read, never stored):

- `this_edition` ("In your library"): one of the hit's ASIN, ISBN or store
  products belongs to an edition an account or a branch holds.
- `other_edition` ("Another edition in your library"): none of those is
  held, but the hit's work is. The work is that of a store listing the
  shared listing pool holds for the hit, or else the work the library's
  resolver would place the hit in, as it places a scanned listing. That is
  another recording of the book, or the same recording from another store.

A held hit also carries `library_languages`, the languages the library
holds its work in: each held edition's own language and each language its
stored audio reads in, since one file can carry readings in several
(`held_work_languages`; see [A file in several
languages](../server/media.md#a-file-in-several-languages)). The row adds
them to "Another edition in your library", and to "In your library" when
there are two or more.

A held hit also carries `library_work_id`, the library work it is a copy
of. A hit on another edition opens its own recording's page (see [Book
pages](#book-pages)). The page of a held one (`/books/{work_id}`) loads that work and shows the library's own record of the
book (normalized genres, language, the stored cover, the patron's state),
with the Library's Play and Acquire when the viewer may use them, so a
book looks and acts the same from Search as from the Library.

For a patron with a scope, a hit whose held work the scope hides is marked
as one the library does not have: `in_library`, `library_languages` and
`library_work_id` stay empty. The scope can hide a book by a library tag or
a collection, which the store's own listing never carries, so the hit itself
may still be in the results.

Stores give ISBNs where they can: Audible's catalog `isbn` attribute and
Libro.fm's product ids are ISBNs, and Chirp, which lists none, names a
publisher's cover image after the edition's ISBN-13, which the Chirp plugin
reads when the file name is a valid ISBN-13. Chirp's typeahead rows, which
lead page one of a Chirp search, ask for the runtime, publisher and series
too.

Series names are cleaned when a hit arrives: a trailing edition marker and
the word "Series" are removed (`King and Maxwell (abridged)` reads
`King and Maxwell`, `King & Maxwell Series` reads `King & Maxwell`). The
`series` filter and the web app's series choices treat `&` and `and`, case
and accents as the same, so one series is one choice whichever store spelled
it.

| Param | Notes |
| --- | --- |
| `q` | Query (min 2 chars) |
| `page_size` | Default 24, clamp 1–48 (`limit` still accepted) |
| `cursor` | Opaque hex cursor (per-source page counters + query fingerprint) |
| `sort` | `relevance` (default) / `popularity` / `rating` / `title` / `author` / `price` / `length` / `for_you` ([the taste match](#the-taste-match)) — storefront rank (`rankHint`: every bundled store declares it for relevance, only Audible for popularity; hits without one come after the ranked ones); host re-ranks price/length/rating/title/author. Rating sort uses a Bayesian average of `rating_overall` with `rating_count` (prior mean 4.0, strength 100) so tiny sample 5.0s do not outrank high-volume 4.8s |
| `sort_dir` | `asc` / `desc` (defaults: desc for relevance/popularity/rating/price; asc for title/author/length). Relevance ignores direction for ranking |
| `field` | Optional scoped search: `author` / `narrator` / `series` / `genre` |
| `rank` | `meaning` (default) / `store` — how a `relevance` page is ordered; see [Ordering a page with its meaning](#ordering-a-page-with-its-meaning) |
| `lang` | Default language (BCP-47); hard-include when `language` omitted |
| `language` | Comma-separated language codes to include |
| `all_languages` | `1` / `true` — no hard language filter |
| `author`, `narrator`, `series`, `genre`, `source` | Comma-separated includes (OR within a kind, AND across kinds) |
| `exclude_source` | Comma-separated store ids to hide (empty = all sources, including future) |
| `exclude_narrator` | Comma-separated substrings; GUI **Hide Virtual Voice** sends `Virtual Voice` |
| `min_match` | `60` or `80`: keep hits whose [`taste_match`](#the-taste-match) is at least that; one with none known is left out |
| `min_rating` | Keep hits with `rating_overall >= min` or missing rating |
| `min_length_minutes` / `max_length_minutes` | Runtime bounds; missing length still passes |

Response envelope: `{ items, page_size, has_more, next_cursor?, sort, sort_dir, unanswered? }`.
Hits may include catalog `price_cents` when the storefront provided it (no
purchase-hints round-trip). The UI infinite-scrolls with `next_cursor` and
dedupes rare cross-page `work_key`s. Facet option lists grow from loaded pages
(not full upstream facet counts). Typeahead still uses a small first page
(`page_size=10`).

A store has 7 seconds to answer a page, and the stores have 10 seconds in
all when filters drop so much that more of their pages are needed. A store
that the `source` and `exclude_source` filters leave out is not asked. One
that fails or runs out of time is named in `unanswered`, and the pages after
this one do not ask it again. The web app says so above the results
("GraphicAudio did not answer."), with a button that searches again.

GraphicAudio has no search API, so its plugin reads the store's search pages.
It keeps each page it read for five minutes, so a later page of results does
not read the earlier ones again. When the full text matches nothing, it sends
all of the shortened forms of the text at once and takes the longest that
matches, instead of trying them one after another. Once a shorter form has
matched, a longer one gets one more second to answer.

### Ordering a page with its meaning

A store orders its results by its own relevance, which matches words. When
the answering node has the library's embedding model, a page sorted by
`relevance` is also ordered by how close each result is to the query in
meaning (`crates/bookclerkd-works/src/search_rerank.rs`):

1. The query is embedded as a query. Its vector is shared with the
   Library's search by meaning, which keeps the last 32.
2. Each result on the page is embedded as a document from its title with
   its subtitle, its authors and its series, and nothing else. A search page
   carries little more, and short texts keep a page of 24 results never
   seen before at about 0.7 s on one core with the default model
   ([Embedding benchmarks](embedding-benchmarks.md)).
3. Each result has two places: its place in the stores' order and its place
   by closeness to the query. The page is ordered by the sum of the two.
   Between results with the same sum, the one that fits the searcher's
   [taste profile](#the-taste-profile) better comes first, and the
   stores' order decides between the rest. The taste never passes a better
   match of the query. A result's fit is the one its shelf card and its
   radar show: it is read from the vector stored or kept for the text a
   candidate is embedded from (see [Vector spaces](#vector-spaces)), with
   each axis's strength. The model is not asked for it. A
   result with no such vector, or a profile of another space, has no
   known fit and keeps the stores' order. A result must do well in
   both to lead, so an exact title match the stores put first stays near
   the top. The equal weights are a first setting, not yet measured on real
   searches.
4. A model plugin runs its calls one after another. A call whose caller
   stopped waiting before its turn came is skipped, but one already under
   way runs to its end. The model therefore works for a search
   in a task of its own that holds one of two slots until the model has
   answered (up to the model call's own timeout). What it made is kept for
   the next search of that page. A search that finds both slots taken, and
   whose vectors are not all in the cache, asks the model for nothing and
   keeps the stores' order.

The page is ordered before it is returned, so nothing moves after a client
shows it. Only the results of one page are ordered among themselves: pages
still follow each other in the stores' order.

Result vectors are never stored. A store's catalog is not the library's, so
they stay out of the `embeddings` table and live in a cache in memory (the
last 4,096 texts of the current model). A result seen again, on a later
search or a repeated page, costs nothing.

The model gets at most 3 seconds, inside what is left of the search's
15 second budget. The page keeps the stores' order, and the search answers
as before, when:

- the node has no embedding model (the hash stand-in carries no meaning and
  is never used here);
- the model misses the deadline, for example a sleeping model plugin that
  must first load its model, or fails;
- the page has one result, or less than 250 ms of the budget is left;
- the search is scoped with `field`, which asks for a name, or sorted by
  anything but `relevance`;
- the client sent `rank=store`. The web app does for the suggestions under
  the search box, which are asked for while the person types.

Per-user Discover defaults live on `GET`/`PATCH /api/preferences`:
`discover_sort`, `discover_sort_dir`, `discover_language` (the language of
search and the shelves; `null` = the browser's in search and the
[reader's](#recommendation-ranking) on the shelves), `discover_excluded_sources` (empty = all stores including future; the
shelves of a listed store's feeds are hidden with it),
`taste_chart` (how [My Taste](#my-taste) draws the taste: `treemap`, the
default, `sunburst` or `bubbles`). `library_layout` there is how the
Library shows its titles: `shelves`, the default, `covers` or `list`,
`store_search_layout` how store search shows its results: `covers`, the
default, `list` or `prices`, `discover_layout` how Discover shows its
shelves: `spotlight`, the default, or `shelves`, and
`show_taste_match` whether books show [the taste match](#the-taste-match)
(`true`, the default). The match is still sent when it is `false`: the web
app leaves it out.

Audible Discover browse uses public `GET /1.0/catalog/search` (website index).
The older `GET /1.0/catalog/products?keywords=` filter often omits titles that
still resolve by ASIN (e.g. English *A Game of Thrones* `B002UZZ93G`).

## Surfaces

| Surface | Commands / routes |
| --- | --- |
| CLI | `bookclerk discover recommend` (prints shelves), `embed`, `sync-listening`, `wishlist …` |
| Daemon | `GET /api/discover/recommendations` (stored feed, rows of 20), `GET /api/discover/shelves/{shelf_id}` (one shelf's See all page), `GET /api/discover/status`, `POST /api/discover/refresh`, `GET /api/discover/search?q=` (paged multi-store catalog browse + typeahead), `POST /api/discover/taste/radar` (one book on the viewer's taste radar), `GET`/`PATCH /api/discover/taste` and the [My Taste](#my-taste) routes, `POST /api/discover/purchase-hints` (+ `/batch`), `GET`/`POST` `/api/wishlist`, `DELETE /api/wishlist/{uuid}`, `GET /api/request-queue`, `GET`/`PATCH /api/preferences` |
| GUI | **Discover** — personalized rows with **See all** (`/discover?shelf={id}`) + catalog search (filter rail, sort + direction, language, Hide Virtual Voice); **My taste** (`/taste`) — the viewer's taste and their choices for it; **Wishlist** — personal list with global queue sidebar |

A patron's scope ([ADR](../adr/patron-scopes.md)) filters the feed and
catalog search on each answer, after the stored feed is read or the
stores have answered. The page index can't judge titles the library
doesn't hold, so each card or hit is checked by its own metadata
(`WorkScope::admits_unheld`): authors, narrators, series, genres and the
store's explicit flag (`is_explicit`, merged across stores so that one
explicit mark wins). Shelves left empty are dropped. A search page keeps
its cursor, so it can come back short while more pages follow. When the
scope can't be read, the answer is refused, never sent unfiltered.

Wishlists are **store-agnostic**. Every wish names the library work it is
for: adding one resolves its ASIN, ISBN, title and authors the way a scan
resolves a listing. A book the library does not hold gets a catalog work and
edition (no listing or holding), with ids derived from what it was resolved
from, so two people wishing for the same ASIN share one work. Wishes for one
work in one [recording track](#recording-tracks) are one queue entry, and a
person's second wish for a work in a track they already wish for (or for any
recording, when they wish for one track) returns the first. Such a catalog
edition names no track: nobody picked its recording, so its wish wants any
recording until a store lists the edition. The wish's `work_key` is derived on read from its
identifiers, for display matching only. The global queue ranks with
**overall / operator** taste plus `wish_count × 40`. Every viewer sees the same
queue order; Discover personalizes the feed (including wishlist items).

### Picks from linked installs

A person bound on linked installs (a branch and its library, a branch
patron's [patron link](../server/sign-in.md#patron-links) and the
library, or a library card's clerk and its library) gets the other
side's Discover picks too ([ADR](../adr/person-state.md#linked-recommendations)). The
dialing side trades stored feeds at most once every 30 minutes per link
(`person_links.feed_at`), and `bookclerk_discover::linked_feed_for`
builds what it sends: the person's stored feed as it stands, flattened
best first, with up to four storefront editions per card of the same
class as the card's first row, never a request card, and never a card
back to the install that ranked it.

The receiver (`LibraryStore::store_linked_cards`) resolves each card into
the shared listing pool as a listing of `library:<origin>` with product id
`<store>:<product>`, keeping the card's identifiers, store link and
non-member price, and stores it as the person's candidate under the key
`linked:<link>|<hops>|<origin>`. Linked candidates count in every seed
scope, carry the reason "Picked from the stores of …", and resolve their
purchase hint and store editions to the real store's listing, never the
`library:` pair. A candidate the sender stops naming is dropped on the
next exchange and skipped two days after its last one; leaving or
rebinding the link deletes its candidates. Only hop-1 candidates go on,
as hop 2 with the receiver's name for their origin.

### Store feed shelves

A storefront that declares `catalog.feeds` publishes ranked lists (see
[Feeds](../plugins/abi.md#feeds)). The store fetch (`fetch_one_store` in
`bookclerk-discover`) refreshes them:

1. It asks `listFeeds` when the store's last answer for that region is
   older than a day, or two days when the fetch has room for one call at
   most, so that call can go to a feed page instead of naming the feeds on
   every daily fetch (`store_feed_lists` keeps its time, so an answer that
   named no feeds is not asked again either; the time is read before and
   after the rows, which come in keyset pages, and rows that do not all
   carry an unchanged time are a list published during the read, taken as
   unread rather than as fresh), keeps the feeds whose
   regions are empty or name the region, and replaces the store's rows in
   `store_feeds` in one batch (title, subtitle, kind, attribution, refresh
   interval and list position). Naming the feeds is a store call: it is
   reserved against the durable allowance and counts against the fetch's
   budget. Rows are kept per storefront instance, so two instances of one
   plugin with different settings keep their own feeds; when both publish
   the same feed id they share its shelf. A failed call keeps the stored
   list. A stored list that cannot be read is not taken as empty, and a
   store that never answered `listFeeds` has no stored list: the store is
   asked again when the allowance permits, and while the list stays
   unknown, or when a new answer cannot be stored (the stored list
   is used then, the one ranking reads), the fetch counts as incomplete.
   Descriptors are read in keyset pages within the database plugin's
   result limits.
2. It reads each feed through the store-call cache like any other store
   call (one call key per feed and region), up to 100 entries (audio
   entries and work recommendations together). A feed's
   answer is reused for as long as its `refreshEveryHours` says (never
   under a day, at most 30 days); a feed that declares none is read
   daily. Each page is a call: a feed reads no more pages than the
   fetch's call budget has room for, every page is reserved against the
   durable allowance before it is asked for, and new feed reads stop once
   the store fetch's 20-second deadline has passed (checked again before
   each later page). Each page has its own 10-second store-call timeout,
   so a read ends within the time left plus one call. A page that fails
   or times out fails the whole read, so a failed
   read never stores part of a list: the last answer stays, and the fetch
   counts as incomplete, so the feed's saved candidates are kept beside
   the other answers. A read the fetch's call budget, the allowance or
   the deadline stops with pages left is treated the same way: nothing is
   stored, so the last answer stays and is read again on a later fetch.
   The five-page cap is not such a stop; a read that reaches it, or the
   100-entry cap, has read all of the list Discover uses. The daily
   prune of `discover_store_calls` keeps an answer whose call key a
   `store_feeds` row names for 32 days, the longest interval honoured
   plus the shelf grace. A feed the budget or the deadline leaves unread
   also leaves the fetch incomplete. A feed the store answers to its last
   page with no audio entries is stored as an empty answer, so its old
   entries leave the shelf at once. A store answer whose cache write fails
   leaves the fetch incomplete too, so the saved candidates stay. Each audio entry of a store that sells becomes a candidate whose origin is
   `on {feed title}` and whose `rank_hint` is its list rank. A print or
   ebook entry, and every entry of a catalog-only storefront (one whose
   `portalAuthMode` is `none`, so nothing on it can be bought, such as an
   audiobook chart from the `bestsellers` plugin), recommends its work
   instead: a finished read writes each
   entry that carries a valid ISBN to `store_feed_works` (position, rank,
   ISBN-13, title and authors), and an entry without one is no
   recommendation. The ISBN also joins the
   [edition lookup queue](#edition-lookups).
3. For a feed work whose lookup has found audio editions, a store that
   declares ISBN lookup is asked `catalog_detail_by_isbn` for each audio
   ISBN (at most 200 ISBNs read per fetch, at most 12 new calls per
   fetch, each reserved against the allowance like any store call, and
   keyed by store, ISBN and region). An answer is reused for 30 days
   (`ISBN_ANSWER_MAX_AGE`) and costs no call, so each day's 12 calls go
   to ISBNs further down the lists, and all 200 are reached in 17 days.
   An empty complete answer is cached too. Once it is 3 days old
   (`EMPTY_ISBN_ANSWER_MAX_AGE`) the ISBN is asked about again, after
   those never asked about, so an audiobook that goes on sale later is
   still found. Prices are not kept that long: a stored price counts for
   a day and is then asked again. An answer from an earlier day does not
   count as the store answering now, so a store that is down keeps its
   saved candidates. A hit becomes a candidate with origin
   `on {feed title}` and the work's list rank as its `rank_hint`. Hits
   of earlier days follow those of the subject's seeds and genres, which
   are priced first.

#### Edition lookups

A print bestseller names a print ISBN; Discover shows audio. The
`edition_lookup` job (see [Jobs](jobs.md)) turns each queued ISBN into
a work of the book model and its audio editions:

1. `edition_lookups` holds one row per ISBN, written as `queued` when a
   feed first names it. A sweep every 10 minutes queues the job when a
   row is due, so a new feed entry is looked up within about 10 minutes.
2. Each batch asks the metadata providers' `editions` method (see
   [Metadata providers](../plugins/abi.md#metadata-providers)) for 20
   due ISBNs with the audio media kind, at most 20 batches per job with
   a 2-second pause between them. A batch is smaller than the contract
   allows, so a provider that spaces its requests to a rate limit still
   answers within the call timeout. The job stops early when a whole batch
   fails, such as when every provider is rate limited.
3. An answer that places the ISBN in an edition group with work
   identifiers creates or finds the catalog work the same way a wished
   listing does (by strong identifiers, never by title), records the
   providers' work ids in `work_identifiers` (at most 11), and stores up
   to 16 audio ISBNs. When several providers know the ISBN their answers
   are added together, and a group without work identifiers (Hardcover)
   still adds its audio ISBNs. The row becomes `placed` and is looked up again
   after 30 days.
4. A clean answer that names no work is a miss, asked again after 30
   days. A failed answer is retried after one minute, doubling per
   attempt, up to one hour. A refresh of a placed row that fails or
   misses keeps its work and audio ISBNs.

The `discover recommend` CLI path, which ranks without the stored pool,
reads the same feeds straight from each store that answers them and
builds the same shelves. It follows each feed's pages while its call
budget lasts, within the same page and entry caps (audio entries count
toward the 100-entry cap before compilations are left out, as on the
daemon), leaves out a feed whose page fails or whose budget runs out with
a cursor left, and asks the storefronts even when the library
has no taste seeds yet (feeds and deals need none).

The rank job then builds one shelf per stored feed,
`feed:<storefront id>:<feed id>` (the storefront's plugin id, as in
`from_<store>`, such as `feed:chirp:top-deals`), titled with the feed's
title and subtitled with its publisher. A recommendation sits on the
shelf when its card's edition, or any of the store editions merged into
the card, is an entry of the feed's last answer, when the card's work is
a feed work's placed work, or when its edition's ISBN is one of a feed
work's audio ISBNs, as long as that answer
is no older than the feed's refresh interval plus two days; its place is the lowest rank among them. The shelf
keeps the list's order: no series cap and no reordering for the first
screen (the first six titles may repeat a title an earlier shelf opened
with), also when a patron's scope drops cards and the other shelves'
first screens are handed out again. Wished titles stay on their own shelves, an owned work never
reaches a feed shelf, and a shelf still needs eight titles to be stored.
Feed shelves come after the starter genres and before the **Picked for
you on {Store}** shelves.

Hide every feed shelf with the `feed` kind, or one with its id. The
retired `chirp_deals` preference still hides Chirp's two deal feeds.

### Shelf taxonomy

| Shelf | Kind id | Signal |
| --- | --- | --- |
| On the wishlist | `requests` | Open shared wishlist items, first on the page and in the viewer's own taste order (tiny wisher avatars on each card) |
| Finish these series | `finish_series` | Incomplete series + next index; series take turns |
| From what you follow | `follows` | Unheld books of the series and people the person [follows](#follows); series take turns |
| Pick up where you left off | `keep_listening` | Active / multi-book listening in a series; series take turns |
| Because you wishlisted {Title} | `wish` (`wish:dune`, …) | One of the person's own open wishes (newest three): the titles the stores related to it (nearest the wish by meaning first), then the titles nearest its work by meaning (up to 20, nearer than the middle candidate; needs a model's vectors), then related titles farther than that middle (a broad genre list reaches far). At most three by one author and two of one series lead the row; titles held back for that follow them, so a wish known only through its author's books keeps its shelf |
| More from {Author} | `author` | Liked-author overlap (top authors) |
| If you like {Author} | `because` | Related/similar titles **not** by that author |
| Narrated by {Narrator} | `narrator` | Liked-narrator overlap |
| Because you like {Genre} | `genre` | Category/subject overlap from finished titles |
| Similar to your books and wishes | `similar_taste` | Titles that fit the taste by meaning, in order of that fit alone (a liked author or narrator does not move a title up this shelf), at most two by one author. Its first 20 places are shared out between the interests by how much of the taste each is ([Share](#the-taste-profile)) |
| Popular in {Genre} | `starter_genre` (`starter_genre:fantasy`, …; a label in a non-Latin script also carries eight hex digits of its hash, so two such genres never share an id) | Genre browse: the genres the taste leans to, and the starter genres while it is thin |
| {Feed title}, subtitled with its publisher | `feed` (`feed:<storefront id>:<feed id>`, such as `feed:chirp:top-deals`) | A list a storefront publishes, in the list's own rank order; see [store feed shelves](#store-feed-shelves) |
| Picked for you on {Store} | `from_store` (`from_audible`, …) | Titles no personal shelf took, under the store where they cost the person least, ordered by their fit to the taste by meaning (the fit the radar shows), equal fits in ranking order, the first 20 places shared out between the interests as on the similar shelf |
| Top picks for you | `top_picks` | Fallback when every other shelf is empty |

Shelf **titles** stay dynamic (`More from {Author}`, …). Prefs filter on stable
**category tags** carried on each recommendation (`finish_series`, `author`,
`genre`, …), not on human-readable reason strings.

All kinds are **offered by default**. Each user hides shelves via
`disabled_shelves` in `/api/preferences` (Discover settings in the GUI). The
recommendations endpoint applies the caller's prefs server-side; the API still
returns `shelf_kinds` so the prefs UI knows what can be toggled.

Kind matching: `author` hides every `author:…` row; `from_store` hides all
`from_*` rows; `feed` hides every `feed:…` row; exact ids like
`finish_series`, `from_chirp` or `feed:chirp:top-deals` also work.

## Store links and pricing

Discover shows **one card per work**, and every card shows one recording
of it. Which cards belong together comes from the library's data model, never
from comparing titles and authors:

- Candidates read from the shared listing pool carry the work and the
  expression (`expressions.id`: one recording or text) their listing resolved
  into; a live store hit carries the work the library's resolver places it in
  (`LibraryStore::work_for`), when there is one. Each wish carries its work,
  and the queue entry carries the edition the newest wish names and that
  edition's expression.
- Listings of **one recording** (the same expression, or a shared ISBN or ASIN)
  are one card, with `store_editions` and a price for each store that sells it.
- Listings of **one work in different recordings** (a narration and a full-cast
  dramatisation, or two narrators) are one card too, but it keeps the owning
  recording's cover, text and prices; the other recording adds only its taste
  signals (score, reasons, shelf tags). A wish always owns its work's card and
  keeps the edition it names, so **On the wishlist** shows the wished edition.
  Between store cards, the higher-scoring one owns the card.
- Cards with no work and no shared identifier stay apart, even with the same
  title.

Live prices use **public** storefront endpoints (no auth). The Discover feed
loads with `no_purchase_hints=true`; the GUI:

1. Progressively reveals shelves and cards while scrolling. A shelf adds
   eight cards at a time and keeps at least a screen's width of cards past
   the visible ones, adding the next eight once less than that is left.
2. Prices **a shelf at a time**: once a shelf is within half a screen of
   the viewport, every card it has added looks up its prices and details
   together, and each new group of eight does the same as it is added.
3. **Batches** those lookups into `POST /api/discover/purchase-hints/batch`
   and `POST /api/discover/title-meta/batch` (24 titles at most per
   request). Lookups asked within 60 ms share a batch, at most two
   batches of each kind are in flight at a time (lookups asked meanwhile
   go out together in the next one, and a group larger than one batch
   sends its parts at once), and a title already waiting is not asked
   twice.
4. Lets **covers go first**: each batch waits until the covers on screen
   have loaded, for at most 2 seconds, so on a small machine covers never
   queue behind store lookups. Only covers that are loading and on screen
   count; one off screen or clipped by a shelf does not.
5. Keeps each finished answer **per title** for the tab (prices 10
   minutes, details 6 hours) in memory and `sessionStorage`, and puts only
   the titles it lacks into a batch, so a reload or a return to Discover
   asks nothing it already has. The batch routes are `POST`s and API JSON
   is `no-store`, so the browser's HTTP cache never holds them. Signing out
   clears this cache, since prices depend on the viewer's linked stores,
   and an answer to a lookup still running then is neither kept nor shared
   with the next viewer.

The daemon still searches **all** stores, then highlights `best` using the
caller’s associated accounts (portal account links, or all operator accounts)
as a **membership** signal: linked stores are compared at member price; other
stores at list / non-member price; the shelf shows the global cheapest of those
effective prices. Client-supplied `preferred_sources` are ignored.

Each store is asked about a card the strongest way it supports
(`store_query_opts` in `bookclerk-discover`):

1. By the product the card already names at that store (`lookup = product`).
2. By the card's exact ISBN, when the store declares `catalog.priceByIsbn`.
3. By the card's exact ASIN, when the store declares `catalog.priceByAsin`.
4. Otherwise by title and authors (`lookup = title`).

Of the first-party storefronts, Audible declares ASIN lookups and Libro.fm
ISBN lookups. Chirp and GraphicAudio, whose catalogs know neither, are
asked by title, as are Audible and Libro.fm for a card without the
identifier they take.

A title search can match another recording of the book (a full-cast
dramatisation for a narration), so a store answers it with **records**:
every priced listing the search found, each with its full catalog record
(see [Price lookups](../plugins/abi.md#price-lookups)). The host stores the
records in the [shared listing pool](#shared-listing-pool), which resolves
each one into a recording, and keeps a record's price only when the record
carries the card's ISBN or ASIN or the pool placed it in the same
expression as the card's own store editions. Titles are never compared, and
the store's own pick is not used. Placing the records shares the batch's
deadline; when it fails or runs out, only records that carry the card's
ISBN or ASIN price it, and the store counts as one that has not answered,
so the card asks it again. Placement keeps running after the
deadline (at most two batches' placements at once), so the card's next
ask finds the records in the pool. The batch logs one line per store
counting the records it returned, kept and dropped, and why each dropped
record was dropped (card not pooled, record not pooled, another
recording). An exact ISBN or ASIN answer is the card's edition
and is kept as is. A store that answers a title search with one bare hint
and no records (a guest from before records) is kept only when the hint's
title and authors match the card's, as before. The single-title route
prices its card through the same batch path.

A bare hint can still name another recording than the card's. Before
answering, the purchase-hint routes and the wishlist's own price
lookup drop every price whose product the
[shared listing pool](#shared-listing-pool) places only in another
expression (recording) than the card's own store editions
(`retain_card_recording` in `bookclerk-discover`, reading
`LibraryStore::listing_expressions`). A card that names no store edition
but an ASIN is checked as that Audible product. A price for a product the
pool never listed stays, and so does every price when the pool knows none
of the card's editions.

A store's product id names one edition per marketplace, and the same id
can name another recording in another marketplace. So the card's editions
and its prices are placed by the pool's listings in the card's own
marketplace (its `region`); a product the pool lists in no such
marketplace falls back to its listings in every marketplace. Title-search
records are pooled under the card's marketplace, and catalog search places
its hits the same way.

The batch route checks all of its cards in one pool read with its own
1.5 second budget after the batch answers, so a batch that used its whole
10 seconds is still checked; the wishlist's check shares its enrichment
budget. When the pool read fails or runs out of time,
the prices stay unchecked: a Discover answer is marked `incomplete`, so the
page shows it but asks again later, and a new wish is saved with the
resolved prices.

A page of cards is priced with **one call per store**: the batch route
sends every visible card's query to each deployed store's `purchaseHints`
entrypoint together, each asked the strongest way the store supports (see
above), so Audible prices up to fifty titles in one catalog request and
Chirp prices a page in one aliased GraphQL query; Libro.fm and GraphicAudio
have no bulk endpoint, so the SDK's default `purchaseHints` looks their
titles up four at a time inside the guest. A store's plugin
answers up to three price calls and, on lanes of their own, four searches
or title details at once, beside whatever scan or download its plugin is running, so the shelves of a page
do not wait for each other; a batch the page stopped waiting for is
cancelled at the store's plugin. Audible and Chirp resolve
the titles whose product id they already know first, then look the rest up
by title for at most five seconds, so a slow search never costs a known
title its price; Audible prices each query in its own marketplace. A store gets
**10 seconds**; one still working then counts as timed out.

**Stored prices answer first.** Before any store is asked, the batch reads
the [pool's](#shared-listing-pool) prices of its cards' recordings, in the
card's marketplace. One quoted in the last 6 hours answers for its store
(the last hour when one book is asked about), and that store is not asked.
An older one, up to a day, is shown only for a store that has not answered
when the reply goes out. A price whose sale has ended counts as none. For a
card that names a product at the store, only that product's price counts.
`priced_at` on each hint says when the store quoted it.

A page does not wait for the slowest store. Once some store has given a
price, the reply goes out after at most 2.5 seconds
(`StoreWait::FirstPrices`). The slower stores' lookups go on, and their
answers are kept for the next ask. A card asked about again while a store
is still on it waits for that lookup and does not start a second one. When
the page is left before the reply, its lookups are cancelled. A new wish's
prices, which are asked for once, wait for every store
(`StoreWait::AllStores`).

Each store's answer about each card is kept on its own for 10 minutes. That
includes an answer that the store does not sell the title. A store that
timed out, failed, is paused, or marked the title `incomplete` (a guest out
of its own time budget does so for titles it never tried) has not answered,
and nothing is kept for it. The reply then carries the prices of the other
stores, `incomplete: true` and the missing stores' ids in `unanswered`.

An offer from a title search counts only when the listing pool places it in
the card's recording. When the pool doesn't hold the card's own edition yet,
the offer is held and the answer isn't kept. When another store's records may
have added that edition, the held offer is placed again in the same lookup,
without asking its store twice. An offer the pool could not store because
other writes kept changing its rows leaves its store unanswered.

The page shows what it has and asks again after 2, 5, 10 and 20 seconds, which
asks only the stores still missing. It joins each reply store by store: a
store that answered replaces what the card knew of it, and one that has not
keeps the price it had. The card names the lowest price of them, so a cheaper
one that comes late takes its place. The price table shows "…" only for a
store still awaited, and "No answer" once the last try is over. A book's
page and the wishlist ask again in the same way.

Cards show a price before any lookup: a candidate read from the pool
carries its listing's `non_member` offer when it was quoted in the last day
(by anyone's fetch), and at the end of each store's fetch the
`discover_candidates` job prices up to 120 distinct titles of the rest in
one `purchase_hints` call, so a refresh after a wish asks the store only
about titles it has not priced. The answers are stored as the listings'
offers: the list price as `non_member`, a member price as `member`. The
card shows the non-member price as the store's list price and the live
lookup refreshes it on screen when the card scrolls into view. A live
lookup writes its prices to the pool too, after the reply, for the products
the pool lists. Member prices are
applied only for stores the viewer has an account with, decided server-side
as before. A store paused for rate limiting is not asked, a 429 here pauses
its live lookups too, and a failure or timeout leaves the rest unpriced until
a card asks.

A book's page also draws what it cost over time, from
`POST /api/discover/price-history` (`price_history` in
`bookclerk-discover`). It takes the same body as a price lookup, reads the
stored history and asks no store. Per store it answers one listing: the one
the card names there, else the cheapest of the same recording. It gives the
prices the viewer pays, so a member's only where they have an account. The
chart appears once a price has changed or two weeks have passed.

Stores are paused in two ways. A store that answers **429** returns
`rate_limited` with its `Retry-After`, and its price lookups are left alone
for that long (at most fifteen minutes), or for a minute that doubles on
each repeat when it did not say; a store that answers again closes the
pause. A store that times out three lookups in a row is paused for five
minutes (the breaker logs `price lookups paused after repeated timeouts`),
then tried again. The single-title route honors the same pauses.

## Non-goals (this iteration)

- Chirp personalized endpoints that require a logged-in session
  (`currentUserRelatedAudiobooks`, …)
- Multi-region storefront merchandising (US only for now)
- Bulk Open Library harvest (use dumps)
- Paid WorldCat / Goodreads providers (Hardcover is an optional metadata
  plugin, `hardcover`; see [Integrations](../server/integrations.md#open-library-audnexus-and-hardcover))
- A long-running vector DB sidecar
- Audible Spatial/Atmos (L1) merchandising
