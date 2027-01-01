# ADR: Sharing catalog results in Discord

- **Status:** Accepted. Supersedes the audience and receipt rules in
  decisions 16 and 18 and the discovery rules in decisions 21, 23 and
  25–27 of the [Discord bot](discord-bot.md).
- **Date:** 2027-01-01
- **Related:** [Global catalog](global-catalog.md),
  [Genre vocabulary](genre-vocabulary.md)

## Context

People in a channel want to discuss a book or series together. A
member looking up a price or checking a library needs their own answer.
Discord fixes the audience of a deferred response before those lookups
finish. A shared message can remain active while multiple readers use it.

## Decision

1. **Set the audience before looking up a book.** Replace the registered
   `/search` with `/book`. Always request a public reply giving one best
   match from the global catalog. Never check a reader's links on this
   path. The private search form in `/help` and legacy search interactions
   stay private in every scope. Automatic search uses the library chosen
   in decision 6 of the original record. A pending link, failed link
   check or offline library cannot trigger a catalog search.
2. **Open personal actions privately.** Use the public work ID to look
   up the library of the reader pressing **My access & prices** or
   **Details**. Recheck the link before returning personal prices.
   A confirmed holding suppresses every shopping link and can have a
   sign-in link to the library's own public HTTPS page. Never edit the
   shared message with an individual reader's answer.
3. **Show one work across formats.** Keep author and series next to
   the cover. Separate access, facts and the synopsis into text blocks.
   Expand longer text and edition notes with Discord's
   [collapsible component](https://docs.discord.com/developers/components/reference#collapsible).
   Group links by format. Check at most one audiobook ISBN and one ebook
   ISBN for public prices in parallel. Downpour can search audio, Google
   Play can search ebooks and ThriftBooks can search print or audio CDs.
   An ISBN without a known format can support a ThriftBooks search only.
   Search links make no stock or price claim. Add no referral identifiers.
4. **Resolve a single series.** Start with general ranked matches,
   including book titles. Allow one more metered series field search.
   Retain raw memberships when display names coincide. Sort known
   positions and keep unknown positions separate. If membership is
   uncertain, share the best general book match. As with `/book`, even a
   generic rate limit response to `/series` requests public visibility.
   Other command limit failures stay private.
5. **Accept a general recommendation query.** Send the original query
   to unified search with the recommendation option. Resolve identifiers
   directly. For a few complete phrases the catalog expands the text for
   semantic retrieval. Check both concepts against up to eight candidates.
   Preserve quotes, filters and exclusions. Require a credit and reject
   records known to lack useful details. Treat a missing metadata response
   independently for each book.
6. **Follow strong title matches.** For an exact top-scoring title or
   a series supported by two top results with the same credit, allow
   one more search with a normalized title and author. Prefer sequels
   in reading order. Keep the original hits on failure. Extra searches
   share the 19-second deadline and reserve five seconds for metadata.
7. **Share suggestions and club decisions.** In a server, a bare
   `/recommend` opens a form before posting the query and suggestions.
   In a DM with the bot it still asks for private picks. Only server
   installations have club preferences and nominations. When a nomination
   takes longer than 600 ms, finish the private receipt before posting a
   successful nomination once. Never retry an uncertain announcement.
   The shortlist remains authoritative. Share accepted withdrawals,
   nonempty club lists, polls, winners, invitations and the starter guide.
   Keep manager and account controls private.
8. **Keep navigation independent.** Show up to five recommendations
   together, five series volumes per page or three private search
   matches. Read public IDs from the app's own signed menu, up to
   25 for series. Fetch only the selected page. Middle series pages
   share a heading with the first book so five covers and both paging
   buttons fit. Keep controls if a cover fails. If the native layout
   fails, retry as text in the original response.
9. **Keep podcast browsing separate.** In a server share the podcast
   search and first results. Open show and episode details privately.
   Validate artwork hosts and paths in the catalog and bot, including
   TWiT audio and video art. For a show without indexed episodes,
   look up at most ten recent ones by public Apple Podcasts show number.
   Recheck the show and track on selection. Send no reader information,
   query, feed URL or transcript to the directory.

## Consequences

Each reader can follow a different book or episode without overwriting
anyone else's choice. Discord can force a private response for a user
installation when a server restricts external apps. The bot does not
store searches for paging. Live results depend on catalog coverage,
and an unavailable directory can leave a show without an episode list.
See the [command visibility table](../../tools/discord/README.md#who-sees-each-command-in-a-server).
