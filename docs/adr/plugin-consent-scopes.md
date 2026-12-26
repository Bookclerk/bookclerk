# ADR: Consent scopes for what a plugin learns and sends

- **Status:** Accepted (2026-12-22); extended to bindings by
  [Plugin activity bindings](plugin-activity-bindings.md) and
  [Plugin library bindings](plugin-library-bindings.md)
- **Date:** 2026-12-22
- **Related:** [Host event names](host-event-names.md),
  [Event delivery model](event-delivery-model.md),
  [Plugin capabilities v3](plugin-capabilities-v3.md),
  [Library catalog network](library-catalog-network.md)

## Context

A plugin that subscribed to an event listed it in the consent summary by
its name, and the Administrator accepted the whole list or none of it.
Three things were missing:

- **A choice.** One unwanted subscription meant refusing the plugin.
- **Plain words.** `progress_updated` does not say that the plugin learns
  what each patron reads.
- **The person.** Most plugins need the fact ("a book arrived"), not whose
  account it came from. Every subscriber received both.

OAuth solves the same problem with scopes: named permissions in a tree,
read and write apart, that a person can turn down one by one.

## Decision

1. **A scope is `<area>[.identity]:<access>`.** The host's areas are
   `library.books`, `library.downloads`, `library.holdings`,
   `activity.wishlist`, `activity.follows`, `activity.progress`,
   `activity.ratings` and `activity.reviews`. A plugin's own event is
   `plugins.<event>`. Access is `read` or `write`.
2. **Authors declare events, never scopes.** The host maps each
   `[[events.consumers]]` and `[[events.producers]]` row to its scope, so a
   manifest cannot name a scope that differs from what it subscribes to.
   Several events of one area are one row on the consent screen.
3. **Who it is about is a scope of its own.** Without
   `<area>.identity:read` the host removes the patron, the store account and
   the holder from an event before the plugin sees it, on delivery and in
   `env.EVENTS.read` alike. The keys are gone rather than null, so a plugin
   can tell "not allowed" from "nobody".
4. **A plugin says what it cannot run without.** A row is optional unless it
   has `required = true` and a reason. An Administrator may turn down any
   optional scope and the plugin runs without it. Turning down a required
   one leaves the plugin off. `bookclerk-plugin check` warns about a plugin
   that requires everything it asks for.
5. **A refusal is remembered.** It is stored beside the approval, so an
   upgrade does not ask again, unless the new version needs that scope to
   run. A version that needs a scope nobody approved is not started, and the
   version already running stays. A changed approval restarts a running
   plugin, since a process keeps the approval it started under.
6. **Only the host writes its own areas through events.** `library` and
   `activity` events come from the host alone. `:write` exists today for
   `plugins.<event>`.
7. **Plugins may share an event name.** A subscriber receives an event from
   every plugin that publishes it, now or later, unless its row names
   publishers with `from`. Those are plugin keys, not ids, since any package
   can carry another one's id. Each named publisher is a scope of its own.
   Approving the event from any publisher covers each single one, and never
   the other way around.
8. **The decision is made where the event is handed over.** The host checks
   the approved scopes when it routes an event, again when it delivers it,
   on every read, and when an event would wake a suspended delivery, so
   neither a queued event nor a saved wake filter outlives its consent.
9. **The Administrator decides for the library.** Patrons have no switch of
   their own yet. A branch's operator approves the same scopes for what runs
   on their machine.
10. **Answering a webhook is approved by name.** A webhook with
    `respond = true` speaks for the library to an outside service, so it has
    its own binding token, `webhook_respond:<name>`.
11. **So is everything a manifest lists by name** (2026-12-25). One
    `webhooks` or `plugin_kv` token covered every row, so a new version
    could open another public address or namespace under an old approval,
    and notification types asked for nothing. Each row now has its own
    token: `webhook:<name>`, `kv:<BINDING>` and `notify:<type>`. `sockets`
    and `secrets` stay single tokens: a socket connects only where the
    network grant allows, and a secret has no value until an operator
    enters it.

## Alternatives

- **One switch per event.** Exact, but a plugin that follows downloads
  would show five rows that say the same thing.
- **Scopes written in `plugin.toml`.** Closer to OAuth, but it lets the
  scope and the subscription disagree.
- **Refusing two plugins that publish one event name.** Simple, but a price
  watcher then could not work with every storefront that reports prices.

## Consequences

- A plugin must work without its optional events and without names. It asks
  `env.EVENTS.granted(scope)` when it wants to say so to its operator.
- An invocation opened for one account may only read events whose identity is
  approved, because answering for one account already says whose they are.
- A small household can guess who finished a book without a name, so the
  consent screen marks every `activity` scope as sensitive.
- Host bindings that change the library can use the same tree with `:write`.
