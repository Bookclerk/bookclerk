# ADR: Sharing catalog results in Discord

- **Status:** Accepted. Supersedes the permission, audience and receipt
  rules in decisions 5, 8, 16 and 18 and the discovery rules in decisions
  21 and 23–27 of the [Discord bot](discord-bot.md).
- **Date:** 2027-01-01
- **Related:** [Global catalog](global-catalog.md),
  [Genre vocabulary](genre-vocabulary.md)

## Context

People in a channel want to discuss a book or series together. A
member looking up a price or checking a library needs their own answer.
Discord fixes the audience of a deferred response before those lookups
finish. A shared message can remain active while multiple readers use it.

## Decision

1. **Set the audience before looking up a book.** Share results by
   default for `/book`, `/series`, `/recommend`, `/podcasts`, `/nominations`
   and `/picks`. Honor `private:true` on each command from the initial
   response. The search forms in `/help` use the shared default. Retire
   the previous search command and private search form. Reject an unknown
   or malformed option before looking up a book.
2. **Open personal actions privately.** **Check pricing** and **Details**
   use the library of the reader pressing the control. Use a catalog work
   ID for a public catalog result. Recheck the link before returning
   personal prices. Only private replies show quoted amounts.
   **Check pricing** shows the title, match, ownership or prices
   and actions. Both private views can include a score and a locally
   rendered PNG attachment comparing up to six named interests, using
   the library's own scale. Ask for these only on a single private match.
   The club comparison never requests these dimensions. A private book lookup and **Details** from a list show the
   full work and its prices. The optional `withAccess` search flag asks
   the library to include a fresh first holding only on a private lookup.
   A confirmed holding suppresses every shopping link and can have a
   sign-in link to the library's own public HTTPS page. Never edit the
   shared message with an individual reader's answer. For an unheld
   audiobook, the library can supply its own Discover page for a verified
   store and product. Require the same public origin and read scope as
   a holding link. Keep personal quotes visible and restrict store buttons
   to the lowest verified cash price per format and currency, including
   ties. Omit generic searches from these linked replies.
   Offer **Add to wishlist** only for an unheld, identified book with
   an optional wishlist grant. Separate the sealed selection's purpose
   from reading a book. Recheck the patron, permission and holdings on
   selection. Keep the idempotent confirmation private.
3. **Show one work across formats.** Keep author and series next to
   the cover. Separate access, facts and the synopsis into text blocks.
   Expand longer text and edition notes with Discord's
   [collapsible component](https://docs.discord.com/developers/components/reference#collapsible).
   Group links by format. Compare up to three compatible editions per
   digital format with Apple. If no recording ISBN resolves, require
   one audiobook with the exact public catalog title and credit.
   Keep the lowest verified US price per format. Exclude Google Books and Google Play
   destinations, including those returned by a linked library.
   Prefer a verified DRM-free Libro.fm download, comparing up to three
   public ISBNs. On priced offers use that preference to break ties.
   For Downpour, compare up to three public audio ISBNs and prefer a
   downloadable audiobook. For ThriftBooks, match the store's new,
   in-stock offers to up to six confirmed print ISBNs. Select the
   cheapest in USD and link to the specific inventory item. Only
   private responses show prices. Keep personal access checks bound
   to the selected recording regardless of alternate store editions.
   An ISBN without a known format can support a ThriftBooks search only.
   Search links make no stock or price claim. Add no referral identifiers.
4. **Resolve a single series.** Start with general ranked matches,
   including book titles. Allow one more metered series field search.
   Retain raw memberships when display names coincide. Respect explicit
   requests for a trilogy or tetralogy. Exclude conflicting authors,
   boxed sets and repeated positions. Sort known positions and keep
   unknown positions separate. If membership is uncertain, show the best
   general book match. Keep the audience the reader chose, including
   on a rate limit response.
5. **Accept a general recommendation query.** Send the original query
   to unified search with the recommendation option. Resolve identifiers
   directly. For a few complete phrases the catalog expands the text for
   semantic retrieval, including genre and setting requests such as
   `martian space opera`. Check both concepts against up to eight
   candidates. Use series order and catalog evidence of recognition
   to distinguish similar genre matches. For a popularity request,
   check up to 25 candidates. Prefer works with a matching subject
   and a cataloged bestseller listing when the reader asks for sales.
   A blurb promoting the author cannot establish a work's sales.
   Accept up to 500 characters on `/book` and `/recommend`. Use
   [synopsis retrieval](../../tools/catalog/README.md#search-by-plot)
   alongside the existing global index for free-text descriptions.
   For a description of an unknown book, check the same full batch
   for distinct clues in the synopsis. A shared passage carries more
   weight than scattered mentions. Keep semantic matches available
   even when readers and publishers describe a plot in different words.
   Preserve quotes, filters and exclusions. Require a credit and reject
   records known to lack useful details. Treat a missing metadata response
   independently for each book.
6. **Follow strong title matches.** For an exact top-scoring title or
   a series supported by two top results with the same credit, allow
   one more search with a normalized title and author. Prefer sequels
   in reading order. Keep the original hits on failure. Extra searches
   share the 19-second deadline and reserve five seconds for metadata.
7. **Share suggestions and club decisions.** Use the global catalog for
   `/recommend` with a `query` unless the reader chose `scope:library`.
   With no query, ask the linked library for up to five suggestions.
   An explicit `scope:global` requires a query. Share those picks unless
   the reader requested a private reply. Only server installations have club preferences and
   nominations. When a nomination takes longer than 600 ms, finish
   the private receipt before posting a successful nomination once.
   Never retry an uncertain announcement.
   The shortlist remains authoritative. Share accepted withdrawals,
   polls, winners, invitations and the starter guide. Keep empty-list
   hints, confirmations, preliminary vote counts and account controls private.
8. **Keep navigation independent.** Show up to five recommendations
   together or five series volumes per page. Read public IDs from the
   app's own signed menu, up to 25 for series. Fetch only the selected
   page. Middle series pages share a heading with the first book so
   five covers and both paging buttons fit. Keep controls if a cover
   fails. If Discord rejects the native layout, retry as text in the
   original response.
9. **Keep podcast browsing separate.** The chosen audience sees the
   search and first results. Open show and episode details privately.
   Validate artwork hosts and paths in the catalog and bot, including
   TWiT audio and video art. If neither the index nor the public
   feed provides episodes, look up at most ten recent ones by public
   Apple Podcasts show number. Recheck the show and track on selection.
   Show the publisher website alongside Apple when available. Prefer
   the selected episode's own website, falling back to the show website.
   Keep Apple episode links specific to the selected show and track.
   Preserve the current card on failed navigation. Allow one metered
   retry for a temporary catalog failure when returning to a show.
   If a track cannot be established, label the show destination explicitly.
   Send no reader information, query, feed URL or transcript to the
   directory.
10. **Choose the source independently of the audience.** Return one
    match for `/book`. A linked library takes precedence using decision
    6 of the original record. Only `scope:global` or a confirmed absence
    of links in automatic mode permits a global search. `scope:library`
    requires a link. A pending link, failed check, miss, timeout or
    offline library never triggers a global search. Keep the existing
    `search` question on the library connection. Both `/series` and
    `/recommend` default to global for a query and honor an explicit
    library choice. A second library series lookup stays on the same
    link. Selecting shared library results requires a public credit match.
11. **Share only bibliographic fields from a library.** Strip library
    names, local selection handles, ownership, links to the library
    and all prices from a shared answer. A private library answer can
    carry a short-lived selection bound to its patron. On a shared card,
    derive the pricing control from a normalized title prefix and a
    checksum of the complete normalized title and author credit. Search
    the public catalog with the prefix only on selection. Require a match
    on both fields before checking access for that reader. A control
    grants no access to a library.
12. **Let Discord enforce command permissions.** Default `/pair`,
    `/unpair`, `/vote`, `/pick` and `/clearclub` to **Manage Server**.
    Discord administrators can delegate them. Accept signed interactions
    without a second member permission test, including the private
    controls issued by those commands. Require the server installation
    and the bot's ability to post cards or polls where needed. Retain
    library authorization and confirmation. Restrict both suggestions
    and deletion for `/withdraw` to the nominator before voting.
13. **Recover missing podcast details by show.** When artwork, text
    or episodes are missing, the catalog may read a bounded part of
    the listed public feed. Allow only known HTTPS hosts and paths.
    Check the single allowed redirect. Send no Discord identity or
    query. Preserve indexed pages. Otherwise list up to 32 complete
    recent episodes in pages of ten. Resolve each choice by exact ID.
    Hand off every successful read to the catalog for background
    ingestion. Keep supplemental data separate from pinned releases
    and notify the regular importer only when live imports are enabled.

## Consequences

People can share a library title without giving others access to the
library. Those titles and suggestions can reveal reading interests.
The command descriptions and starter guide explain how to request a
private answer. A shared title may lack a pricing action or a reliable
catalog match. Each reader can follow a different book or episode
without overwriting anyone else's choice. Discord can force a private
response for a user installation when a server restricts external apps.
The bot does not store searches for paging. Live results depend on
catalog coverage, and an unavailable directory can leave a show
without an episode list.
See the [command visibility table](../../tools/discord/README.md#who-sees-each-command-in-a-server).
