# ADR: State that follows the person across libraries

- **Status:** Accepted (2026-12-09). Implemented: person records over
  branch links and library cards (progress, bookmarks, finished marks,
  ratings, tags, follows, taste exclusions, wishes, held evidence and
  follow notices), linked recommendations, and patron links for every
  other patron of a branch. Amended 2026-12-22: reading status and days,
  reviews, and the language of a position cross too. Amended 2026-12-24:
  a work split carries its copies to linked libraries. Amended 2026-12-25:
  the language of a bookmark crosses too.
- **Date:** 2026-12-09
- **Related:** [Library catalog network](library-catalog-network.md)
  (libraries are boundaries), [Event delivery model](event-delivery-model.md),
  [Global catalog](global-catalog.md) (catalog ids),
  [BookclerkSQL v2](bookclerk-sql-v2.md),
  [Libraries and branches](../server/branches.md#a-persons-state-on-every-library)

## Context

A person can reach several libraries: the library they joined from their
own branch, the branch itself, and later the libraries a clerk holds a
library card for. Before this decision nothing of the person's own state
crossed a link. A book listened to from library B showed as unlistened on
library A, and A's Discover never learned of it. Follows and finished
marks had to be made again on each library.

The catalog network ADR says events never cross a library boundary. That
rule is about the plugin event bus: a library's plugins on a branch are
job runners, not subscribers. It says nothing about the person's own data.
Crossing events would not solve the problem anyway. Events name
library-local ids, cover everyone in the library, have a delivery TTL and
no backlog, and would run another library's plugins on foreign data.

Work, edition, series and person ids differ between libraries. Titles are
never compared. The [global catalog](global-catalog.md) id is the match
when both sides have one; until it is assigned, strong identifiers (ASIN
with marketplace, store product id, OpenLibrary id, an ISBN that reaches
one work) are.

## Decision

Keep the event bus library-scoped, and add a second rule beside it: **a
person's own state follows the person across the links that bind them**,
as their store connections already do.

### Who is bound

- A link binds one person on each side. On a branch it is the user the
  link is bound to (the Owner who joined); on the library it is the user
  who owns the branch's node row. A library card binds the Owner who
  signed in on the clerk (or its only active Owner) to the card's person
  on the library, over the clerk socket: one link per person and clerk
  install (`clerk:<user>:<clerk>`) on the library, `card:<library>` on
  the clerk.
- Any other patron of a branch binds themselves with a **patron link**:
  a library card sign-in with the scope `person:sync`, approved by the
  person on the library, whose token the branch seals for that patron
  (`patron:<library>:<user>` on the branch, `clerk:<user>:<branch>` on
  the library). The token opens no HTTP route; on the clerk socket it
  hears only `person` and gets `out_of_scope` for books and copies. One
  account on the library is linked by one patron of a branch at most,
  so no two readers split its queue. A patron already bound by the
  branch's own link has nothing to link.
- **Linking is the consent.** There is no separate switch. The join pages
  and the patron link's consent page say that the person's activity is
  kept in step with the other library, and who can read it.
- A library card's link that exchanges nothing for 30 days is let go on
  the library without taking anything back: what the clerk sent is the
  person's own state there. It is bound again, with everything queued,
  when the clerk returns.
- Leaving or revoking the link deletes what the other side received over
  it: the link's records, and any row whose state is still the one such a
  record wrote. A row is taken back in one batch with its record, only
  while no local write marked the row since and no newer record (another
  key for the same book, or a local write) was written onto it; a held
  record whose newer version came over the link goes back to the version
  written before it.
  Resetting taste choices deletes the left-out works a few dozen at a
  time, each batch with their change markers. A work left out after the
  reset read them is newer than the reset and stays.

### Person records

- Each install keeps the bound person's state as **person records**
  (`person_records`): one per person, kind and record key, with a
  version and the record's body. The kinds are progress, bookmark, title
  state (finished, reading status, the days started and finished, ratings
  in tenths of a star, tags), review, follow, exclusion, wish, held and
  notified. A delete is a tombstone: a record with no state.
- A title state carries when its finished mark, reading status, days and
  ratings last changed, and a review when its text did. The receiver
  stores those times with the fields, not the time the record arrived, so
  its [store sync](store-personal-state.md) orders them against the
  store's changes as the sender's would. A change time never follows its
  record's version: a sender lowers one that would (its clock was set
  back), and a receiver refuses the batch. The record as a whole still
  has one version, so the newest title state wins with all its fields.
- A review crosses with its headline, its text and the person's choice to
  let it post on their store account ("Also post on"), so a review
  written on a branch reaches the library's store sync and posts there
  only if the person ticked it. The person's other library is trusted
  with that choice, as it is with their ratings: whoever runs it could
  tick it for them. Removing the review crosses as a tombstone. A review
  the person made no choice for (a work split copied it) says so, and the
  receiver keeps the choice it has, or posts nothing when it has none.
- A progress record names the language of the recording its position was
  measured on, when the files hold a stream per language. The receiver
  keeps it with the position, so a session in another language maps the
  place instead of taking it over; a record that names none clears the
  language it replaces. A position saved without a duration takes the
  edition's catalog runtime only in the edition's own language, since the
  runtime says nothing about another stream. Since 2026-12-25 a bookmark
  record names its language the same way. Since 2026-12-23 it also
  names the furthest place heard in that language, which the receiver only
  raises its own to; the position alone is not taken as heard, because it
  may have been set by hand.
- A wish crosses as open for its work, with the work's title and
  authors; only a cancel is its tombstone. A wish fulfilled or approved
  on one library stays open as a record, so nothing is cancelled behind
  the person's back. The receiver adds the wish for the person's first
  portal identity (a person with none there waits), even for a book it
  does not hold, whose work its title, people and identifiers find or
  make as a wish made there does, and queues its store lookups through
  the wish intake. A cancel cancels the person's open wishes for the
  work and leaves fulfilled ones.
- A held record says the person holds a work on store accounts linked
  to them on the sending library. It is taste evidence on the receiver
  (`person_held_works`), counted among the person's own books in
  Discover, and never a holding: nothing is downloaded or lent for it. A
  receiver that does not know the work keeps the record waiting for
  it, as other records for an unknown book wait. Held
  records are worked out once a day, with the reconcile: the works the
  person's accounts gained get a held record, and a work this library
  said they held that no account holds any more gets its tombstone. A
  record from another library that says they hold a work counts, so a
  library whose own accounts dropped it may hold the other library's
  word until that library's next daily pass.
- A notified record says a follow's new-title notice named a work for
  the person. The library that sent the notice records each work it
  named (`person_notified_works`), and the receiver keeps the same row,
  so its own follow check skips that title: the person hears of a new
  title once, not once per library. A follow of a person bound on any
  link waits 10 minutes for a new title before naming it, so a library
  that learned of it at the same time has a chance to say it already
  sent the notice; the check first applies the records waiting for the
  person, so a notice for a work this library has only just learned of
  is in place. A notice the person has seen is not taken back, so a
  notified record is a tombstone only when the link it came over ends.
- A finish crosses as the sender's title-state record. Progress that
  came over a link and finishes the work here marks the work finished
  but does not mark its title state as a local change, so it cannot
  replace the ratings and tags that arrived with it. When the work's title
  state here is at least as new as the progress record (the position
  waited for the edition's runtime, say), the finished mark and reading
  status stay as they are.
- A record names its book, series or person by **reference**: the global
  catalog id with its type letter when the sender has one, plus strong
  identifiers as the fallback. The receiver resolves the catalog id first
  (`entity_catalog_ids`), then the identifiers. Titles are never used.
- Progress and bookmarks carry over only to an edition matched by catalog
  edition id, ASIN or OpenLibrary edition whose runtime is within 1% (at
  least one minute). A progress record carries the player's duration (or
  its edition's runtime when the player saved none) and a bookmark the
  runtime of its edition for this check. When the sender's runtime is
  unknown, or they differ by more, the record is kept but not written
  onto that edition; when the receiver's is unknown, the record waits
  until its metadata fills it in. A removal is always written.
- A record that would add a row past one of the receiver's limits
  (follows, exclusions, bookmarks in an edition) waits, like one whose
  book is unknown, and lands once there is room.
- A record whose book, series or person is not known yet waits in
  `person_records` and is written when a later pass resolves it. A pass
  reads a bounded number of waiting records, oldest-tried first, and
  stamps the ones that still wait, so they move behind the rest and
  never block a record that could land.

### Versions and merging

- A version is a hybrid logical clock: milliseconds, a counter and the
  origin library id, written as sortable text. A local write mints a
  version later than its own time and than the record last written onto
  that row, so one install's slow clock cannot win forever. A counter
  that would overflow moves the version to the next millisecond. A
  received version may lead the receiver's clock by at most a day.
- **Last writer wins** per person, kind and key. Each write is one atomic
  batch whose statements are guarded by the version (`version < ?` on the
  update of the held row, `WHERE NOT EXISTS` on the insert), so a newer record written
  concurrently is never overwritten. A record made from a marker is
  stored only while the marker still carries the token the pass read,
  and a received record only while its link is still bound, both checked
  in the same batch.
- A received record is written into the library's own tables through the
  same store writes the web app uses, so the receiving library's own
  bumps and events fire. No event crosses.
- Writing a received record is one atomic batch too: its writes into
  the person's table, built by the same helpers but without change
  markers, then the update that marks it written. Every statement is
  guarded by the same condition: the record is still the waiting
  version, the row carries no marker, and no newer version was written
  onto the row. So a local write that lands while a pass runs is never
  overwritten, and a record is marked written exactly when its row was.
  A write that would pass a limit marks nothing and waits.
- Each held record keeps the version last written onto a local row
  (version, body, row and link) apart from a newer version that waits or
  is not carried, so leaving a link can still take back what it wrote.

### Forwarding without loops

- A local write in the person tables also writes a **change marker**
  (`person_changes`) in the same batch, only for a person with a link. A
  pass turns markers into records. A written received record leaves no
  marker (the record itself is queued on the person's other links). A
  marker produces nothing when the
  local state read back equals the newest record for that row, which is
  what stops an applied record from echoing back. Every write gives the
  marker a new token, and a pass deletes only the marker whose token it
  read, so a write that lands during a pass is turned into a record on
  the next one.
- A record made from a local write is versioned by the time of the
  write, and later than the record the row was last written from. Before
  a library or branch stores received records it turns its pending local
  writes into records, and a received record is not written onto a row
  that still carries a marker. So a local write and a record that crossed
  meanwhile settle by version: the newer of the two wins on both sides.
  On a first link, existing state is marked with the time of binding.
- When an Administrator splits a work, each person's title state and
  review are copied to the new work, and both works' rows are marked. The
  identifier that keyed the old records may now name the new work, so
  either book can be the one the other libraries never heard of. The
  person said nothing about it on its own, so what they did say comes
  first. A record held under the row's key moves to the row with its book,
  and is written there again when it says something else (their word
  from before the titles were joined). Otherwise the row becomes a record
  that repeats the joined work's last one, with its version and its link
  and without a choice about posting the review. So any change made since
  wins, a library is not sent back its own words, and one that holds both
  titles as one work keeps its "Also post on" tick. Removing such a copy
  leaves the state of a joined work alone while the other book's record
  stands, and removing the state of the joined work also removes a copy
  that still says the same. Two works that share their only name (one
  ISBN) share its record, which stays the first one's. The work's waiting
  markers become records before the split, and the two works' markers
  right after it.
- A backend migration copies the queued records and the markers with
  the links and records, so nothing waiting to cross is lost.
- Every stored record is queued in `person_outbox` for each of the
  person's links except the one it came over. So a clerk, a branch and a
  library converge through any hop: a second copy of a record is not
  newer and is dropped.

### Transport

- The branch opens every exchange on the node socket it already holds:
  `person.push` sends queued records, up to 500 a frame; `person.pull`
  reads the library's queued records after the branch's cursor. The
  library answers only for a branch node it trusts and only for the user
  who owns it.
- The cursor is the acknowledgement: a pull after a cursor deletes the
  library's queued rows up to it, and the branch deletes its own once a
  push is answered.
- A pass runs when the link connects, on each commit to the person tables
  (commit topic `person`), on the library's `person.changed` wake, and
  every five minutes. On every install a service turns local changes into
  records on each such commit and wakes the branches of the person's
  links, so a change made on a library reaches a connected branch within
  seconds.
- A frame's work is checked again once it is done: the library refuses
  and forgets the link when the branch stopped being trusted meanwhile,
  and a branch forgets a link that was left during the pass, so a
  revocation or leave that races a frame leaves nothing behind. A branch
  client only exchanges for the node id the link holds now.
- A library card's clerk exchanges the same records on the clerk socket
  (`person.push` and `person.pull` there, with its library id as
  `clerk`), in pages of at most 60 KiB to fit that socket's 64 KiB
  frames. The library sends `changed` for `person` on each commit to the
  person tables, and the clerk runs a pass then, on connecting, on its
  own commits and every five minutes, at most once every two seconds.
  A branch runs one such exchange per patron link, to the library's
  address and pinned certificate from its own link.
- The frames are an untrusted-input boundary with the `person_records`
  fuzz target, and on the clerk socket the `clerk_socket_frame` target
  ([fuzzing](../contributing/fuzzing.md)).

### Linked recommendations

- The side that dials (a branch, or a library card's clerk) trades
  Discover feeds for the person a link is bound to, on connecting and
  then every five minutes it looks, at most once every 30 minutes per
  link. One frame carries both directions: `discover.feed` sends the
  dialing side's own stored feed, and the answer, `discover.cards`, is
  the other side's stored feed for the person, as it stands. A feed that
  is missing or older than its inputs is answered as it is (empty when it
  is withheld), marked `refreshing`, and its ranking is queued; nobody
  waits for a ranking.
- A card names a book by its storefront editions (store, marketplace,
  product id, ASIN or ISBN, store link and the non-member price) and its
  catalog metadata: no work ids, seeds, wishes, member prices or books
  the sender holds. At most 60 cards, 4 editions each, 48 KiB a list.
- The receiver stores each card as a listing of the person's catalog
  pool under `library:<origin>`, so it is ranked by the receiver's own
  profile beside its own storefront candidates, in every seed scope. A
  linked card shows "Picked from the stores of A" with A's store link and
  price. Cards expire two days after the sender last named them; leaving
  or rebinding the link drops them at once.
- A card travels two hops at most. A sender passes on its own picks as
  hop 1 and the picks it got as hop 1 as hop 2, with its name for the
  origin; never a card back to the install that ranked it. A receiver
  drops a card whose origin is itself or whose hops pass 2.
- On the node socket the library answers only a branch it trusts, for the
  user who owns it; on the clerk socket, only for the card's person, on
  the link `clerk:<user>:<clerk>`. The lists are an untrusted-input
  boundary with the `linked_feed` fuzz target, and their frames are
  covered by `node_frame` and `clerk_socket_frame`.

### Reconcile and removals

- Once a day per link, every record of the person is queued on the link
  again, except the ones that came over it and the ones already queued.
  A record the other side lost reaches it on the next exchange; one it
  already holds is dropped there as not newer.
- A new link, and a clerk's first pull on a library's link to its
  branch (cursor 0), is queued every record of the person, including the
  ones that came over that link: the patron pulling may not be the one
  who sent them, and only their own pull confirms what is queued.
- A removal record (a tombstone) is kept 180 days after its last write,
  then dropped. An install offline for longer may keep a row the person
  removed elsewhere.

### Deviations from the approved design

- Each received record is one atomic batch guarded by its version, not
  one store transaction per frame. The records of a frame are
  independent, and the guard gives the same last-writer-wins result
  under concurrent writers. A 500-record frame in one transaction would
  make about 2,000 statement round trips inside the 2-second transaction
  deadline, and a batch also runs under every test database profile. A
  frame sent again after a lost answer is not answered from a receipt;
  every record in it is simply not newer.
- Acknowledgement is the pull cursor, not skip-locked outbox claims. Only
  the dial-lease holder of an install's shared branches runs the link
  client, so one sender per link is already guaranteed.
- Linked cards carry no `held` flag and no shelf: a stored feed never
  holds books its install holds, and the receiver shelves cards by its own
  ranking. A card may carry the global catalog id, but the receiver
  resolves it by its identifiers, and the sender's position is not a
  ranking input.

## Consequences

- A book listened to, finished, shelved, rated, reviewed, tagged,
  bookmarked, wished for, followed or left out on one install, or held on
  the person's linked
  store accounts there, shows on every install the person is bound on,
  within seconds while connected; a missed wake is caught by the next
  five-minute poll, and a large backlog may take several polls.
  Discover on each library reads it from that library's own tables.
- Each library keeps its own catalog, stores, model and ranking. No vector
  crosses, so linked installs may run different embedding models.
- The receiving operator runs the database and could read the rows.
- A person's Discover shelves on one install include picks ranked by
  their other linked installs, ordered by this install's profile.
- A new title by a series or person followed on several linked installs
  reaches the person as one notice. When two installs learn of it more
  than 10 minutes apart, the later one has the earlier one's record by
  then; when they learn of it within the same 10 minutes and neither
  record arrives in time, each may send one. A linked person's notices
  come 10 minutes after the title is known.
- Every patron of a branch can keep their own state in step with their
  account on the library; unlinking, the library ending the session, or
  the branch leaving deletes on the branch what came over the patron's
  link.
