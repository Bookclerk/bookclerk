# ADR: State that follows the person across libraries

- **Status:** Accepted (2026-12-09). Step 1, person records over branch
  links (progress, bookmarks, finished marks, ratings, tags, follows and
  taste exclusions), is implemented. The other steps are planned and
  listed under [Consequences](#consequences).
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
  who owns the branch's node row. Library cards (the clerk socket) and
  other patrons of a branch (a per-person sign-in) bind the same way in
  later steps.
- **Linking is the consent.** There is no separate switch. The join pages
  say that the person's activity is kept in step with the other library.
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
  state (finished, ratings in tenths of a star, tags), follow and
  exclusion. A delete is a tombstone: a record with no state.
- A finish crosses as the sender's title-state record. Progress that
  came over a link and finishes the work here marks the work finished
  but does not mark its title state as a local change, so it cannot
  replace the ratings and tags that arrived with it.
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
- The frames are an untrusted-input boundary with the `person_records`
  fuzz target ([fuzzing](../contributing/fuzzing.md)).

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

## Consequences

- A book listened to, finished, rated, tagged, bookmarked, followed or
  left out on one install shows on every install the person is bound on,
  within seconds while connected; a missed wake is caught by the next
  five-minute poll, and a large backlog may take several polls.
  Discover on each library reads it from that library's own tables.
- Each library keeps its own catalog, stores, model and ranking. No vector
  crosses, so linked installs may run different embedding models.
- The receiving operator runs the database and could read the rows.
- Planned steps:
  - wishes through the receiving library's wish intake, held evidence,
    library cards on the clerk socket, a daily reconcile and a 180-day
    tombstone sweep;
  - linked recommendations: a branch asks each linked library for the
    person's stored Discover feed and ranks it with its own profile, two
    hops at most, both directions, with its own fuzz target;
  - patron links: any patron of a branch binds themselves through a
    `person:sync` sign-in.
