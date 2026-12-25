# ADR: One host event states one fact

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-12-22
- **Related:** [Event delivery model](event-delivery-model.md),
  [Store state sync](store-personal-state.md), [Playback](playback.md),
  [Library data model](library-data-model.md)

## Context

The host publishes an event when something changes in the library, and both
plugins and the host's own services consume them. The set grew one feature
at a time, and three problems showed when it was reviewed as a whole:

- **Two styles.** Holdings had `holding_added` and `holding_removed`, while
  downloads, wishes and follows had one `*_changed` event with a status
  field. A plugin that only wanted failed downloads received every step of
  every download and threw most of them away. An uploaded book announced a
  status change but no `book_acquired`, so Audiobookshelf was never told.
- **Audio in the names.** `playback_progress` cannot describe how far
  someone is in an ebook, which the library's model already allows for.
- **Gaps the host filled by hand.** Ratings, reviews and reading status had
  no events. Store sync was called directly by each route that changed
  them and kept its queue in memory, and Discover waited for its daily
  refresh to notice a rating.

What a plugin may subscribe to is also going to be the unit an
Administrator consents to, and a status field cannot be consented to on
its own.

## Decision

1. **One event, one fact.** An event's name says what happened, and no
   consumer has to filter on a status field to learn it. A new state gets a
   new event. The acquire state has `book_queued`,
   `book_download_started`, `book_acquired`, `book_acquire_failed` and
   `book_acquire_reset`; wishes, follows and holding access are split the
   same way.
2. **One event for one fact, too.** `book_acquired` is published for a
   book's files arriving by any route, and nothing else announces it.
3. **Names fit every kind of book.** Progress events are
   `progress_started`, `progress_updated`, `progress_finished` and
   `progress_synced`. They carry `mediaKind` and a `fraction` that means
   the same for a recording and an ebook, beside the audio's position. The
   table behind them is `edition_progress`. The player, its routes and its
   play sessions keep the word playback, because they do play audio.
4. **What a patron records has events:** `reading_status_changed`,
   `rating_saved`, `rating_removed`, `review_saved` and `review_removed`. A
   review's words are never in an event.
5. **A reading or wishlist event names its origin**: the patron, a store
   sync (and which store), a linked library, an import, or for a wish
   Bookclerk itself. A consumer that writes
   changes itself can then leave its own alone.
6. **Events carry ids a plugin can use.** A holding event names the
   store's product id, the ASIN and the ISBN beside the host's row ids, and
   a wishlist event names the book.
7. **The host consumes its own events.** Store sync and Discover learn of a
   patron's changes from these events and not from calls in each route, so
   every writer (the web app, player apps, imports, linked libraries)
   reaches them alike.
8. **Only the host publishes them.** Both SDKs and the manifest check refuse
   a plugin that declares one of these names as a producer.

No release has shipped, so the old names were replaced everywhere at once
and have no aliases.

## Consequences

- A plugin that wants several related facts lists several subscriptions.
- An acquire produces three events (queued, started, acquired) where it
  produced three before under two names, so the outbox grows no faster. A
  rating, a review and a shelf move each add one row.
- Store sync is a durable job. It survives a restart, runs on a node that
  has the storefront and retries, where a queue in memory did none of
  these.
- Reading events say what a person reads and thinks of it. A plugin needs an
  Administrator's consent for them, and a second one to learn who it was (see
  [Plugin consent scopes](plugin-consent-scopes.md)).
