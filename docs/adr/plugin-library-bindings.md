# ADR: Bindings for what the library and the stores hold

- **Status:** Accepted (2026-12-23). `env.LIBRARY` later gained
  `fingerprints` ([Contributing audio fingerprints](fingerprint-contribution.md))
  and `listings` ([Edition claims](global-catalog.md#edition-claims)), and
  `env.DISCOVER` gained `matches`
  ([How a book goes with a patron](discord-bot.md#how-a-book-goes-with-a-patron)),
  the one lookup that answers store prices and links to a patron who may
  see them. Both `books.get` and `matches` can also give a patron a public
  book page for a visible holding with `library.books:read`
- **Date:** 2026-12-23
- **Related:** [Plugin activity bindings](plugin-activity-bindings.md),
  [Plugin consent scopes](plugin-consent-scopes.md),
  [Library data model](library-data-model.md),
  [Patron scopes](patron-scopes.md)

## Context

With [activity bindings](plugin-activity-bindings.md) a chat bot can add a
wish, but only for a book whose id it already has. It cannot answer "do we
have this?", offer the right edition, or say that a download is ready.
Events tell a plugin what changed since it was installed, never what was
there before.

## Decision

1. **Two bindings, named as their scopes.** `env.LIBRARY` has `books`,
   `downloads` and `holdings`, for the scopes `library.*` that events
   already use. `env.DISCOVER` has `search` and `shelves`, for the new
   scopes `discover.search` and `discover.shelves`. They follow every rule
   of the activity bindings: declared in the manifest, approved one by one,
   checked by the host on each call.
2. **A lookup says whose view it is.** With `forPatron` it answers what that
   patron may see, and a hidden book looks like an unknown one. Without it,
   it answers the whole library, which is what the Administrator approved.
3. **The only change is asking for a download.** `library.downloads:write`
   queues a book that a store account here already holds, as the library's
   own paced download. It cannot buy, cancel, delete or repeat one. For a
   patron it also needs that patron's own right to ask for books. Every
   request that can start a download is in the audit log under the plugin's
   name, before it is queued; one for a book already here changes nothing
   and is not recorded.
4. **Who holds a book is a scope of its own,** as it is for the events. The
   order of a page does not depend on whose a holding is.
5. **Recommendations are always for a patron, and sensitive.** A shelf shows
   what someone likes, so the consent screen marks `discover.shelves` like
   the `activity` scopes. Shelves a patron hides stay hidden.
6. **No prices, links or reasons.** Prices depend on whose membership is
   asked about, and each patron's controls decide whether they see them. A
   store's listing is named by plugin key and product id, which is enough to
   wish for the book. That the library knows a book is for
   `library.books:read` to show, so without that scope no `DISCOVER` answer
   carries a work id.
7. **The running library answers what needs it.** The plugin host reads the
   library's tables itself. Searching by words, queueing a download,
   searching the stores and reading shelves go through one hook the daemon
   installs. A session without it answers `unavailable`. The sessions the
   command line opens for a health check or a test call have no library
   attached, so they get neither binding, like `EVENTS` and `ACTIVITY`.
8. **Calls are limited** to 120 a minute for `LIBRARY`, and to 20 for
   `DISCOVER`, since one search asks every store. The sessions of one plugin
   on a computer share the minute.

## Alternatives

- **Give plugins the web API.** Its routes judge a signed-in person, answer
  far more than a plugin needs, and change with the web app. A plugin would
  hold a token with a person's powers.
- **Search inside each store plugin.** A bot would need every store's
  address and its own matching of editions. The library does both already.
- **A `library.books:write` scope.** Correcting details, removing books and
  editing collections are an Administrator's work, and no plugin has needed
  them. A new area can be added later without changing these.

## Consequences

- A plugin that forgets `forPatron` can show a patron books they may not
  see. The documentation says so, and the consent sentence for
  `library.books` covers the whole library.
- A download request can use up an account's daily pace, so
  `library.downloads:write` belongs with plugins an Administrator trusts.
- A store search from a plugin costs the stores as much as one from the web
  app, and shares its time limit.
