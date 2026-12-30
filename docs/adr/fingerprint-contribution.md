# ADR: Contributing audio fingerprints from a library

- **Status:** Accepted (2026-12-26). The catalog's side is
  [Global catalog](global-catalog.md); the catalog service is not deployed
  yet, so nothing leaves a library until it is
- **Date:** 2026-12-26
- **Related:** [Audio fingerprints](audio-fingerprints.md),
  [Global catalog](global-catalog.md),
  [Bindings for what the library and the stores hold](plugin-library-bindings.md),
  [Plugin consent scopes](plugin-consent-scopes.md)

## Context

A library fingerprints its stored audio, and the global catalog can tell
which recordings are the same once libraries send it those fingerprints.
The `catalog` plugin already looks books up there without saying which. It
could not see a stored fingerprint, and it had nowhere to keep a lasting
key: `env.KV` is plain text, and an operator should not have to make a key
up and paste it in.

## Decision

1. **A read-only binding, not a host job.** `env.LIBRARY.fingerprints`
   lists the stored copies whose every audio file has a current
   fingerprint, and reads a fingerprint's bytes in pieces. It has a scope
   of its own, `library.fingerprints:read`, so a plugin that searches books
   does not learn what the files sound like. The host knows nothing about
   the catalog: any plugin can use the binding.
2. **A listing names the store, not the buyer.** Each copy carries its
   edition's own identifiers and the plugin id of the store it came from.
   It carries no account, patron, path, file name or size. It also says
   which of the identifiers the copy's own store gave (`storeIdentifiers`):
   those that are that store's product id of the edition, by a listing the
   library itself read from the store (not one only a branch or another
   library reported). The library
   keeps one set of identifiers for an edition and not who gave each, so
   an ISBN beside a store's ASIN may be one a metadata lookup found by the
   title, and another store's number says nothing of this copy's audio.
   This is narrower than the rule of the
   [listings binding](plugin-library-bindings.md), and it leaves out an
   ISBN a store gave beside its own number until the library records where
   an identifier came from.
3. **The library makes the key.** A secret setting may say
   `generated = true`. The library then draws 32 random bytes the first
   time the plugin starts, seals them like any other secret and hands the
   plugin the same ones from then on. Nobody types them, no page shows
   them, and `plugins config unset` forgets them. When two computers start
   the plugin at once, the first write wins and both use it. A stored key
   that cannot be unsealed is an error and is never replaced, because the
   catalog knows the library by it.
4. **An hourly run that walks once a day.** The plugin offers what it has
   not settled and uploads only what the catalog asks for. A run stops
   after five minutes or 64 MiB, and the next one goes on from the same
   page. A copy the catalog has answered for is offered again after 90 days,
   or at once when its identifiers or audio change. A copy the catalog
   cannot make sense of is passed over for a week, so it never holds back
   the copies after it. A run works beside the plugin's other calls, so a
   lookup does not wait for it.
5. **Only copies from a store.** An upload may be a private recording, and
   its identifiers are whatever someone typed. The store is known only for
   a file the library recorded as one of its copies. A fingerprint is
   offered only under the ISBN or ASIN that is its store's own number for
   the edition, and a copy without one (a store that numbers its products
   otherwise) is left out. An identifier a lookup found by the title
   would be the same wrong one in every library, since all of them run
   the same lookup, and two libraries are all the catalog asks before it
   publishes a fingerprint under an identifier. An Open Library id is never a store's own number, so none is sent.
6. **On by default with the plugin.** Installing the `catalog` plugin is
   optional, and its consent screen names the fingerprints. The
   `contribute` setting turns sending off and leaves lookups as they are.
   One setting covers every later kind of contribution. The first is
   [what stores say about editions](global-catalog.md#edition-claims), read
   through a binding of its own (`library.listings:read`), and the second is
   [what was heard in transcribed books](global-catalog.md#content-vectors)
   (`library.vectors:read`). An Administrator approves each apart, and each
   works without the others.
7. **The contributor key never reads.** Lookups sign in with a throwaway
   key each time. The key's proof of work (about a minute, once) is done
   only after the catalog answers that it does not know the key, so a
   catalog that is closed costs a library nothing.

## Alternatives

- **The host contributes.** It would need the catalog's address, protocol
  and key inside the host, and a second way out of the library beside the
  plugins' declared networks.
- **Derive the key from the node's identity.** The catalog could then
  recognise a node elsewhere, and a library with two nodes would vote
  twice.
- **Let the plugin write its own secrets.** That is a larger change to what
  a guest may do than one value the host makes.
- **Send every fingerprint without asking first.** The catalog keeps at
  most four different ones per file of an edition, so most uploads would be
  wasted.

## Consequences

- The catalog learns which store editions a contributor key has, and sees
  the address the requests come from, though it stores no address. That is
  the price of contributing, and the setting's text says what is sent.
- A large library takes days for its first walk: a plugin has 120 library
  calls a minute, and each file takes at least one.
- Clearing the key makes the library a new contributor whose word counts
  little for its first 30 days.
- `generated` is part of the settings schema, so the Rust, TypeScript and
  Python tools check it alike.
