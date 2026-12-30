# ADR: A patron's store state syncs both ways

- **Status:** Accepted (2026-12-16). Implemented: the ABI, the SDKs, the
  host's merge, storage, triggers, web API, CLI and app. The Audible
  storefront reads and writes all four fields, and reports the brand
  audio it trims so positions shift between a trimmed copy and the
  store. Chirp reads and writes all four fields, Libro.fm the position
  and finished marks, and GraphicAudio the position for an account signed
  in with the app's streams. Amended 2026-12-16 with rating scales,
  reading status and dates, and stores matched by identifiers (decisions
  9 to 11); the Hardcover plugin is the first store matched by
  identifiers. Amended 2026-12-22: a refused value stays here instead of
  giving way to the store's (decision 4), a first position goes out to a
  title the store holds none for and the products of one work merge
  together (decision 3), a store can stop a batch part-way
  (decision 12), a book's sync waits for the branch that keeps the
  sign-in (decision 7), and a store's want-to-read list and the
  patron's wishlist are kept the same (decision 13). Also amended
  2026-12-22: a patron's change is carried by an event and a job
  (decision 7). Amended 2026-12-27: the Audible plugin keeps its wishlist
  as a want-to-read list, so a store matched by product ids may take
  wishes too; an account's first wishlist sync runs before its first
  scan, and a sync of the whole account works in parts (decision 13).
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
   fields (position, finished, ratings, review, reading status, reading
   dates) the store reads and writes. A store that declares none is never
   asked.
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
   each field by its own change time (`edition_progress.position_changed_at`,
   `user_title_state.finished_changed_at` and `ratings_changed_at`,
   `user_reviews.changed_at`), so an edit of another field never makes an
   older rating look newer. A pulled value keeps the store's change time
   (the write's time when the store gives none), so with one work on two
   linked accounts a pull from the first never outranks a later change on
   the second. A store that
   reports no position or review never clears Bookclerk's; a position of
   zero with a change time is a restart and moves the patron to the
   start. A position syncs only when the two timelines agree within 1%,
   so a different recording never moves the patron. The store's timeline
   is the runtime it reports with the title's state, or, for a title it
   answered for without a position, the runtime its catalog listed at the
   scan (within 1%, or a minute, since stores list whole minutes), which
   is compared only with a runtime measured on the copy, never with the
   listed one handed back. So a
   book the patron never opened in the store's app gets Bookclerk's
   position, but only when the read answered for the title: one the store
   left out, or whose position the plugin could not place, is never sent
   one, nor is one whose agreed position is gone there (started over).
   Several products of the account can be one work (two editions, or a
   title bought twice). They merge as one: the newest value any of them
   holds is written here once (or not at all when Bookclerk already has
   it), and the products holding an older one are sent it in the same run.
   A stored copy may leave out part of the store's timeline (Audible's
   brand intro and outro, when trimming is on): the store fetch reports
   what it cut (`PlainFetch.leadInCutMs` and `tailCutMs`), the acquire
   records it with the copy it wrote (`edition_files`, then
   `edition_copies` once the copy is recorded, so a write that fails is
   made again with it), and the merge adds
   the cut intro to a position it sends and takes it off one it pulls. A
   position keeps the cut of the copy it was measured on
   (`edition_progress`, `playback_sessions`), and it is that cut the
   merge uses, since two copies may hold differently trimmed audio;
   a person with no position yet gets the first destination's. When a
   copy with another cut replaces the one it was measured on, or is
   played, the position moves onto its timeline in the same write. While another stored copy
   still holds audio cut like the replaced copy, the position may be on
   that one and moves only when it is played elsewhere. The baseline's position, and one the store refused, move with it
   when the next merge reads them, so the shift is no change on either
   side. A pulled position inside the cut intro is the copy's start, one inside
   the cut outro its end, and the copy's end is sent as the store's end.
   The runtimes compare with both cuts added back. A copy taken from
   another library does not say what it cut: its cut is unknown, and
   positions on it pass through unchanged, though never as the first one
   sent to a title the store holds none for.
   A pulled value is written only over the row the merge read: when the
   patron changes it while the store is being read, the patron's change
   stays and that field merges again on the next run.
4. **A refused write keeps the patron's value.** The host records which
   value the store refused beside what the store held then. The patron
   keeps the value in Bookclerk, and it is not sent again until it
   changes; once the store holds anything else, that newer change is
   pulled. The store answers one outcome per title, so a refused change of
   several fields is sent again a field at a time: what the store takes is
   agreed, and only what it refuses is held. Ratings, a review and dates
   refused for a title with no shelf (decision 11) are sent once the title
   gets one. A patron's edit is never retried forever and never silently
   lost.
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
   the review's consent before it writes. A patron's
   change reaches the sync as a [reading event](../plugins/abi.md#reading-events)
   whose `origin` is `patron`, and a wish as a
   [wishlist event](../plugins/abi.md#wishlist-and-follow-events) whose
   `origin` is `patron`, or `host` when a follow made it or the store
   lookups placed it on another work: the library-wide consumer `host:store-sync`
   queues one `personal_sync` job per account, which requires the
   storefront's instance and so runs on a node that has it, survives a
   restart and retries. A change a store, an import or a linked library
   made is left to the next scan, so nothing echoes. The syncs while a
   book plays, and before it opens, stay in memory on the node that plays
   it. When another branch keeps the account's
   sign-in and it has expired, the host asks that branch to refresh it
   and runs the book's sync again after 2, 5 and 20 minutes; the first
   run that finds a fresh sign-in ends the wait.
8. **The patron can turn it off.** Each account has a switch on the
   Accounts page, in the web API and in the CLI (`library
   set-personal-sync`); a switched-off account is neither read nor
   written.

9. **Ratings are half stars here and converted per store.** Bookclerk
   keeps a patron's ratings in half stars, 0.5 to 5. A store declares its
   scale in `CatalogCapabilities.ratingScale`: whole stars (the default),
   half stars, points out of a top step (2 to 100), or thumbs with two or
   three states. A whole-star store that also rates narration and story
   apart (Audible) declares `dimensions` and uses the overall, narration
   and story ratings; every other store rates overall only, in
   `PersonalStateEntry.ratingSteps`, and Bookclerk keeps its own
   narration and story ratings. On the way out:

   | Scale | Bookclerk's rating becomes |
   | --- | --- |
   | Whole stars | Stars rounded half up (3.5 is 4) |
   | Half stars | The same |
   | Points | Scaled linearly, at least 1 |
   | Three thumbs | Up from 4 stars, down at 2 or less, neutral between |
   | Two thumbs | Up from 4 stars, down at 2 or less, no rating between |

   On the way in, a thumb up reads as 4 stars, neutral as 3 and down as
   2; points scale to the nearest half star. The merge compares ratings
   on the store's scale and the baseline keeps the step sent, so a store
   value replaces the patron's only when it falls in a different step: a
   3.5 sent to a whole-star store comes back as 4 and changes nothing
   here. A pull from a store with no narration or story rating keeps
   Bookclerk's.
10. **Reading status and dates are fields of their own.** A patron's shelf
    (want to read, reading, read, did not finish, or none) and the days
    they started and finished a title live in `user_title_state` with
    their own change times, and merge like the other fields. Marking a
    work finished without a shelf puts it on read and unfinishing takes it
    off read; putting it on read marks it finished and any other shelf, or
    none, unfinished. Finishing a recording in the player puts the work
    on read as well. A shelf pulled from a store moves the finished flag the
    same way, unless the store's own finished mark was merged in that run,
    and a finished mark pulled from a store that keeps no shelves (such as
    Audible) moves the shelf: finished goes on read, unfinished comes off
    read.
    A store that writes shelves but keeps no finished mark gets a finished
    work without a shelf as read.

    Listening moves the shelf as well (amended 2026-12-22). A minute heard
    in one play session, here or offline in an app, puts a work that is on
    no shelf, *want to read* or *did not finish* on *reading* with the day
    the patron started; reaching the end puts it on *read* with the day they
    finished: for a session played offline, the day it was played, not the
    day the app uploaded it. Only the report that reaches the minute moves the
    shelf, so one the patron picks while listening stays until the next
    session, and one picked after an offline session stays when the app
    uploads it. An offline session older than the place the library holds
    leaves that place alone but still counts for the shelf. A
    work on *read* stays there when it is played again, and a day already
    there is kept. Listening in a store's own app counts the same way: a
    position or finished mark that changed on the store since the last sync
    moves the shelf and dates it by the store's change time, unless that
    store keeps shelves or days itself. The first sync of an account puts
    nothing on *reading* and dates nothing, since it brings in every place
    the patron ever stopped at; a title's first place or finished mark after
    that counts when it is at most 30 days old (each of a work's titles is
    judged by its own last sync), and listening older than a shelf the patron
    picked here does not undo it.
11. **Stores matched by identifiers.** A reading tracker such as
    Hardcover keeps a patron's shelves without selling them, so its
    accounts hold no titles. It declares
    `CatalogCapabilities.personalMatch = identifiers`: the host then asks
    about every work the patron has state for or holds through a linked
    account, keyed by work id, with the work's and its editions'
    identifiers (`ReadPersonalStateParams.titles`, the store's own
    schemes first, at most 16). The store answers every title it placed
    with its own reference (`storeRef`), even one the patron has not
    shelved; the baseline keeps it and the next read and every write
    send it back. The host writes only titles the store has placed, and the
    store answers one title per book of its own, so two works sharing an
    ISBN never share a shelf. The host holds it to that across the whole
    sync, not one read batch: a reference goes to the title whose baseline
    holds it, else to the first title the store gave it to, and every
    other title reads nothing for it and forgets it. Such a store may keep ratings, a review and
    dates only for a shelved title: when a push shelves a title the store
    reported unshelved, the host sends Bookclerk's values with it, since
    the store dropped them with the shelf; one that has no shelf to put a
    rating on refuses it. A store that keeps no review headline answers
    the text alone, or the headline and text joined by a blank line, and
    either form of the agreed review keeps the headline it was sent with. Such
    an account syncs after its scans, which list nothing, and for one
    work after the patron edits it (`personal_sync_accounts_for` includes
    every account syncing for the patron).
12. **A store can stop a batch part-way.** A store that throttles or
    refuses the sign-in after it saved some changes answers the outcomes
    it has with a stop: `stopCode`, `stopMessage` and
    `stopRetryAfterMs`. The host settles the answered changes first, so
    they are never sent twice. On `rate_limited` it waits as asked and
    sends the unanswered and failed ones again; any other stop ends the
    run with that error, exactly as if the call had failed with it.
13. **A want-to-read list and the wishlist are one list.** A store that
    keeps one declares `CatalogCapabilities.wantedTitles` and answers
    `ContentSource.listWantedTitles`: the list a page at a time, each title
    with its name, authors, cover and identifiers, those of its other
    carriers apart. The host keeps that list and the linked patron's
    wishlist the same, both ways, and the later change wins. It is on for
    every account that syncs, with no setting of its own.
    - *What both sides agreed on* is one row per entry
      (`store_wanted_titles`): the store's reference, the wish it stands
      for, and whether the store's list has it. A title only one side has
      is new when no row stands for it, and removed by the other side when
      one does. The first sync has no rows, so it joins both lists and
      removes nothing.
    - *From the store.* A new title becomes a wish unless the library holds
      it. It is found by its identifiers, in any carrier; one they do not
      place is placed by the library's own work identity (the same title
      and authors) exactly as a wish made by hand is. A title that left the
      list has its wish cancelled, unless the library holds the book. That
      counts only after a whole read of the list. A store that answers
      *reading status* is asked for the title's shelf first, so a list that
      leaves a title out by mistake cancels nothing; any other store is
      taken at its list's word. A wish made while the store was being read
      is newer than the removal and stays.
    - *To the store.* There is no method of its own: the host reads and
      writes the title's `readingStatus` through `readPersonalState` and
      `writePersonalState`, so a store that lists
      wanted titles and reads and writes it takes wishes. Wished titles are
      asked for by their identifiers (`ReadPersonalStateParams.titles`),
      also on a store matched by product ids such as Audible: a wished
      title is in no account's library, so it has no product id. A new wish is put on *want to read*
      when the title is on no shelf; a title on another shelf stays there. A
      cancelled wish takes the title off only while it is still on *want to
      read*. A wish cancelled before its title is sent is not sent, and one
      cancelled while the store saves it comes off again in the same sync,
      so the sync's own write never counts as the store's later change. A
      wish is matched by identifiers alone, never by title, since a
      wrong guess would change the patron's account. Wishes for books the
      library holds are not sent, and taking such a wish back clears the
      wishlist alone.
    - *Both sides changed.* A cancelled wish carries its time and the store
      reports when the shelf changed; when the store's is later the title is
      wished for again, else it comes off the list. A title that is gone
      from the store's list has no time, so its removal counts as made when
      the sync finds it.
    - Making or removing a wish syncs that title about a minute later, as
      other edits do; the store's own changes arrive with the sync of the
      whole account.
    - An account that has never synced reads the list before its first scan,
      so the wishes are there while a large library still arrives. The sync
      of a whole account then reads and writes 50 titles at a time and keeps
      each part, so a run cut short has kept what it read.
    - A wish that folds into another one hands its row over, so the fold is
      not mistaken for a cancel.

## Consequences

- A store plugin adds this by implementing two methods; the merge,
  storage and triggers are shared.
- Reviews, with the choice to post them, cross linked libraries as
  [person records](person-state.md#person-records), so a review written on
  a branch reaches the store through the library's sync.
- Accounts whose sign-in is kept by another branch (single-keeper
  credentials) record an error while the sign-in is expired. A book's own
  sync tries again once the keeper refreshed it; the sync of the whole
  account after a scan waits for the next scan.
- Delta reads by sync token are in the ABI, but the host reads by product
  id for now; the token is stored for when it reads deltas.
- A store that cannot clear a rating keeps its rating when the patron
  clears one in Bookclerk. The two then differ until either side changes
  the rating.
- Reading status and dates cross linked libraries with their change
  times, as the finished flag and ratings do, so each library's sync
  orders them the same way.
- A title on a reading tracker's shelf that is not in the library comes in
  only from the want-to-read list, as a wish. Its other shelves sync only
  the titles the host asks about.
- A long want-to-read list lands on the wishlist the first time the
  account syncs, and each new wish is looked up in the stores. The
  patron's whole wishlist, wishes made by following an author or series
  included, lands on the store's list the same way.
- Taking a title off a store's shelf drops what the store keeps with it,
  such as a rating given to a book still marked *want to read*.
- A store with one change time per title (Hardcover dates a whole row)
  reports it for every field, so when both sides changed different
  fields the store's newer row wins only for the fields it changed since
  the baseline.
