# ADR: Bindings for what plugins change for patrons

- **Status:** Accepted (2026-12-23); a second way to link an account is
  added by [Plugin link codes](plugin-link-codes.md)
- **Date:** 2026-12-23
- **Related:** [Plugin consent scopes](plugin-consent-scopes.md),
  [Host event names](host-event-names.md),
  [Store personal state](store-personal-state.md),
  [Patron scopes](patron-scopes.md)

## Context

A plugin could learn what patrons do from events, but it could only change
it from inside a handler the host calls: a store plugin answers
`readPersonalState` when Bookclerk syncs. A plugin that hears of a change by
itself had no way in. The clearest case is a chat bot. Someone types "wish
for this book" elsewhere, and no host call is waiting for an answer.

Such a plugin has a second problem. It knows an account elsewhere, not a
patron, and it must not let anyone there claim to be someone else.

## Decision

1. **A binding per scope, with the scope's name.** The scope
   `activity.wishlist` is `env.ACTIVITY.wishlist` in code, and `patrons` is
   `env.PATRONS`. An author, a reviewer and an Administrator see the same
   words. `:read` covers the area's events and its lookups; `:write` covers
   its changes. Neither includes the other.
2. **The host makes the change and publishes the event.** A plugin asks with
   a call and gets an answer: `saved`, `unchanged`, `outdated`, or an error.
   Subscribers hear only of what happened, with `origin` `plugin` and the
   plugin's key, so a plugin can skip its own changes.
3. **The manifest declares the calls.** `[bindings.activity.<part>]` and
   `[bindings.patrons]` rows list `read`, `write` or both, with the
   `required`, `reason` and `identity` of an event row. `bookclerk-plugin
   check` finds the calls in the sources and warns about rows that are
   missing or unused. What an install asks for is the manifest alone, since a
   scan can miss a call and a native plugin has no sources to scan.
4. **A plugin may act for any patron, and has that patron's powers at
   most.** The consent sentence says "for any patron". A book the patron may
   not see is answered as one the library does not have, a disabled patron
   is refused, and acting for an Administrator gives no administrator
   powers.
5. **Linking an outside account is the patron's own act.**
   `env.PATRONS.linkUrl` makes an address that works once, for fifteen
   minutes. The patron opens it, signs in, reads which plugin and which
   account ask, and confirms. The token follows `#` in the address, so
   neither the server nor a proxy logs it, and only its digest is stored.
   Logs and reports replace it, also in lines the plugin writes.
   An operator acting as a patron cannot confirm one, since the link would
   outlive that session. Using this is optional: a plugin may keep links of
   its own.
6. **The patron sees and can end it.** The patron's settings list the linked
   accounts, each with **Remove**, and what plugins changed in the last 90
   days.
7. **Books are named by id, never by title.** A call names a book by work or
   edition id, by a store's product id, by ASIN or by ISBN. A book the
   library does not know is refused, except for a wish, which is looked up in
   the stores. The wish keeps the names it was made by, so the same name
   finds it again before a store has placed the book. Until then it stays a
   wish of its own, even beside one with the same title: it may be for
   another recording. Once a store has placed it, it joins the patron's wish
   for the same recording.
8. **The newest change wins, and repeating a call is safe,** by the rules
   store sync uses. A time in the future counts as now. The time a patron
   took a review back is kept too, so an older change cannot restore it.
9. **A review is never posted to a store.** A plugin cannot turn on **Also post
   on**, so it cannot publish a patron's words. A lookup says that a review
   exists, never what it says.
10. **Calls are limited** to 120 a minute for `ACTIVITY` and 60 for
    `PATRONS`, for the plugin on each computer that runs it. The sessions of
    one plugin share the minute, so opening more of them asks no more.

Store plugins keep their handlers. The host calls those when it syncs, and
they need no scope of this kind.

## Alternatives

- **An event as a request.** A plugin would publish "please add a wish". The
  plugin gets no answer, every subscriber hears requests that were refused,
  and only the host should act on them. An event is a fact for everyone.
- **One binding for the whole library.** Fewer names, but `LIBRARY.wishlist`
  under the scope `activity.wishlist` says two things.
- **A link the host requires before any change.** Safer for a bot, but it
  rules out plugins that know their patrons some other way, such as from a
  sign-in service. The plugin's author decides, and the consent sentence says
  what that means.
- **Letting an Administrator link accounts for others.** Convenient, and the
  one way to link the wrong person without them knowing.

## Consequences

- An Administrator who approves an `activity` `:write` scope trusts the
  plugin to know who asks. A plugin that matches people by a name they can
  choose lets them act for each other.
- Whoever holds a linked outside account can act for the patron through the
  plugin. The confirmation page says so.
- Looking up what the library or the stores hold needs bindings of its own
  ([Plugin library bindings](plugin-library-bindings.md)).
