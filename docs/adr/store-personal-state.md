# ADR: A patron's store state syncs both ways

- **Status:** Accepted (2026-12-16). Implemented: the ABI, the SDKs, the
  host's merge, storage, triggers, web API, CLI and app. The Audible
  storefront reads all four fields and writes finished marks, ratings and
  reviews; its position write waits on a live check of the listening
  journal.
- **Date:** 2026-12-16
- **Related:** [State that follows the person](person-state.md),
  [Library catalog network](library-catalog-network.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md),
  [Plugin capabilities v3](plugin-capabilities-v3.md)

## Context

A patron who listens in a store's own app leaves a listening position,
a finished mark, star ratings and sometimes a review on the store. None
of that reached Bookclerk, and what the patron did in Bookclerk never
reached the store. Opening a book in the store's app after listening in
Bookclerk started where the store last heard, not where the patron was.

Constraints:

- **Plugins, not host special cases.** How a store reads and writes this
  state is store knowledge. The host keeps one merge for every store.
- **One patron per account.** A store account belongs to one person.
  When several patrons share an account, nothing tells whose position
  the store holds.
- **Untrusted replies.** The store's answer is guest bytes and gets the
  same validation and fuzzing as any guest reply.
- **Never lose a patron's edit.** A store that refuses a change, or a
  sync that runs while the patron edits, must not overwrite what the
  patron wrote.

## Decision

1. **Two storefront methods.** `ContentSource.readPersonalState` reads a
   page of the account holder's state by product id, or a delta since a
   sync token, and `writePersonalState` sends changes and answers one
   outcome per change (applied, refused, or failed and retried later).
   `CatalogCapabilities.personalReads` and `personalWrites` declare which
   fields (position, finished, ratings, review) the store reads and
   writes. A store that declares none is never asked.
2. **The host validates every reply** with a sans-IO check
   (`bookclerk_plugin_abi::personal_state`) and fuzzes it
   (`personal_state_reply`): bounded batches, product ids asked for and
   never repeated, bounded timelines, ratings and review text, a cursor
   that moves, and capped refreshed credentials.
3. **A three-way merge per field.** The host keeps, per account and
   product, the value both sides last agreed on
   (`store_personal_baseline`). A side that differs from that baseline
   changed; when only one side changed its value wins, and when both
   changed the newer timestamp wins, Bookclerk on a tie. Bookclerk dates
   each field by its own change time (`playback_progress.position_changed_at`,
   `user_title_state.finished_changed_at` and `ratings_changed_at`,
   `user_reviews.changed_at`), so an edit of another field never makes an
   older rating look newer. A pulled value keeps the store's change time
   (the write's time when the store gives none), so with one work on two
   linked accounts a pull from the first never outranks a later change on
   the second. A store that
   reports no position or review never clears Bookclerk's; a position of
   zero with a change time is a restart and moves the patron to the
   start. A position syncs only when
   the store reports both position and runtime and the two timelines
   agree within 1%, so a different recording never moves the patron.
   A stored copy may leave out part of the store's timeline (Audible's
   brand intro and outro, when trimming is on): the store fetch reports
   what it cut (`PlainFetch.leadInCutMs` and `tailCutMs`), the acquire
   records it per edition (`edition_timeline_cuts`), and the merge adds
   the cut intro to a position it sends and takes it off one it pulls. A
   pulled position inside the cut intro is the copy's start, one inside
   the cut outro its end, and the copy's end is sent as the store's end.
   The runtimes compare with both cuts added back. A copy taken from
   another library has no cut of its own, so its edition keeps what an
   earlier store download recorded, or nothing.
   A pulled value is written only over the row the merge read: when the
   patron changes it while the store is being read, the patron's change
   stays and that field merges again on the next run.
4. **A refused write still becomes the baseline.** The host records the
   value it pushed, so on the next pull the store's own value differs
   from the baseline and comes back to Bookclerk. A patron's edit is
   never retried forever and never silently lost.
5. **Only an account linked to exactly one patron syncs.** An account
   shared by several patrons is skipped. When the linked patron changes,
   the baselines and sync token are dropped and the next sync starts
   over.
6. **Reviews get their own table, and post only when asked.** A review
   is a headline and text in `user_reviews`. Position, finished and
   ratings sync both ways by default; a review is pushed to the store
   only when the patron ticks "Also post on {store}", because a review is
   public on the store.
7. **When sync runs.** After every scan of an account, and for one work
   after the patron edits it or listens: the first edit or listening
   report waits 60 seconds and later ones join it, closing the player
   waits 5 seconds, and opening a book syncs before the play session
   starts, waiting at most 3 seconds so a slow store never holds
   playback (a run still going when the session opens no longer pulls
   the position, which keeps its old baseline for the next run). Runs of one account never overlap (one lock per account,
   shared by scans and these syncs), and a run re-checks the switch and
   the review's consent before it writes. The sync runs on a
   node whose registry holds the storefront; elsewhere the next scan
   carries it. Pending syncs live in memory, so a restart loses them and
   the next scan catches up.
8. **The patron can turn it off.** Each account has a switch on the
   Accounts page, in the web API and in the CLI (`library
   set-personal-sync`); a switched-off account is neither read nor
   written.

## Consequences

- A store plugin adds this by implementing two methods; the merge,
  storage and triggers are shared.
- Reviews stay in the library where they were written. Carrying them
  across linked libraries, as person state carries ratings, is a later
  change.
- Accounts whose sign-in is kept by another branch (single-keeper
  credentials) record an error instead of syncing until the keeper runs
  the sync.
- Delta reads by sync token are in the ABI, but the host reads by product
  id for now; the token is stored for when it reads deltas.
- A store that cannot clear a rating keeps its rating when the patron
  clears one in Bookclerk; the next pull brings it back.
