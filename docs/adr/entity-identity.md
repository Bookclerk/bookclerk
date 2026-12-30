# ADR: Series and contributor identity

- **Status:** Accepted. Amended 2026-12-26: rows are also joined after they
  were stored, by a shared series or co-author (decision 6), and a series
  entry belongs to a language (decision 7). Amended 2026-12-29: people of one
  name are joined too, unless a store lists two of them
  (decision 8), which replaces "a name alone joins nothing" for people once
  they are stored
- **Date:** 2026-12-06
- **Related:** [Library data model](library-data-model.md),
  [Metadata claims and file sync](metadata-claims-and-file-sync.md),
  [SQL database contract](sql-database-contract.md)

## Context

The library stored one `contributors` row and one `series` row per name:
both tables were unique on `name_key`, the folded name. That joined every
"John Smith" in the library into one person, and every series called
"Legacy" into one series. A page for an author, a narrator or a series
needs the opposite: one row per real entity, stable across stores and
scans, so it can list that entity's books and be followed.

Stores know better than names. Audible lists a series by its own product
id, Chirp and Libro.fm by theirs, and storefronts can report the series
id through `SeriesEntry.storeSeriesId` in the plugin ABI. Two listings of
one book from two stores also already share a work, which the resolver
decided from strong evidence (see the
[library data model](library-data-model.md), decision 4).

## Decision

### 1. Two records are one entity only through evidence

A series or contributor record joins an existing row in only two ways
when it is stored (decision 6 adds what is found later):

- **A store id.** The same store, marketplace and id as a row already has.
- **A shared work.** The row is already credited on the same work (or
  holds an entry for it) under the same folded name.

When a record is stored, a name alone joins nothing (people are joined by it
later: decision 8). A record with neither makes its own row, even
when another row has the same name.

### 2. Store ids live in identifier tables

`contributor_identifiers` and `series_identifiers` hold one row per store
id: the entity, `scheme` (the plugin key of the store that reported it),
`marketplace` (empty for a store without marketplaces) and `value`. The
triple is unique, so one store id names one entity. An entity can hold
several ids, from several stores, and a contributor can even hold two ids
of one store, because stores list one person twice. A metadata provider's
own ids for people (Open Library author keys) are kept the same way,
under the provider's plugin key with no marketplace, and join and merge
people as a store's do; such an id only finds the person the work credits
as an author.

### 3. A store id merges what names made

When a record's store id names one row and its work's credit names
another, the two are one entity. The work's row merges into the store
id's row: its credits or entries, identifiers and earlier merges move to
the survivor, the loser is deleted, and `entity_merges` records the
loser and survivor, so a link to the loser can be followed to the
survivor. There is no automatic split; an Administrator's split is the
way back.

When two works are joined into one (see the
[library data model](library-data-model.md), decision 4), an author or
series both have under one folded name is found on a shared work from then
on, so the joined work's row merges into the survivor's the same way.

### 4. Identity is written with the credits, without reads

Each new row's id is derived from what made it: from the store id when
there is one, otherwise from the folded name and the work. The credit and
series batches choose the row in SQL (the store id's row, else the work's
row, else the derived row, which is inserted only when nothing was found),
then attach the store id and run the merge, in the same batches. Planning
a record that changes anything reads nothing, so identity costs it no
extra round trips. A record that changes nothing else but reports store
ids first checks, in a few keyed reads, that its work's series and
credits carry them, so ids a store starts reporting later are still
attached; a title whose credits, series and store ids are settled writes
nothing.

### 5. Store ids reach the host from the ABI

Series ids come from `SeriesEntry.storeSeriesId` and, for Audible titles,
the series ASIN. Contributor ids come from `Credit.storeContributorId`
(an Audible author ASIN), added to the ABI with the TypeScript and Python
SDKs; a credit without one joins only through a shared work. The same ids
are what a store lists a series or person by (`listSeries`,
`listContributor`; see
[Series and people listings](../plugins/abi.md#series-and-people-listings)).

### 6. What later listings show joins rows that were stored apart

A store without person ids credits one author on each book of a series, and
decision 1 makes a row for each. A pass over the whole library
(`LibraryStore::reconcile_entities`) joins them: about 30 seconds after this
node wrote people or series, whether a scan, Discover, a search or an opened
page brought them (less often when a pass takes over 3 seconds), after a scan
that brought titles, and hourly under the `maintenance.entities` lease, so
libraries filled before a rule existed are put right too.

Two people of one folded name are one when they are credited on one work, when
one store sells books of one series that credit them, or when an author shares
a work with both. A series is known by its name there, unless a store's ids
show that several have it: then only books of one stored series count. Two
series of one folded name are one when one author wrote in both. A shared
author is not enough when a store tells the two apart: both have ids at one
store and marketplace and none in common. The join itself looks for such ids
again, as a scan can add them while the pass runs. `Full Cast` names nobody, so
its rows are always one.

Each join publishes an `edition_updated` for every book that named the row
joined away, in the same batch, so lists, filters and search show the one that
stays.

Then two works are one when they share an author, a series and the place in it,
and their titles, subtitles included, name one book; the
[library data model](library-data-model.md), decision 4, has the conditions.
Works with more titles than a join can check in one statement of any database,
about a hundred, stay apart.

Only works and listings the library vouches for count, both as evidence and as
books to join ([whose word counts](library-data-model.md#whose-word-counts)).
Otherwise a Member's branch could report one made-up book that makes two
people of one name one, or that keeps the library's own copies apart.

Each join is one atomic batch that records the retired id in
`entity_merges`. The hourly pass renews its lease at most every 30 seconds
while it goes on, and stops at the first renewal that finds the lease lost to
another node. Until then its joins stay safe: each one checks what it rests on
in its own batch. The joins of people and of series each stop at the first one
whose rows changed since they were read, because later ones may rest on it;
the next pass goes on. A pass first asks only for names and places held more
than once, so one that finds nothing to join costs a few aggregate reads.

### 7. A series entry belongs to a language

A publisher's series of translations is not the original's. Each
`series_entries` row names the language of the listings that carry it, as part
of its key, and is empty when they name none. A work shows the series of the
recordings the library holds of it, and a series lists only the recordings in
its entries' languages. Each language keeps its own position, because a
translation can be numbered differently.

### 8. One name is one person, unless a store lists two

Most stores give people no ids, and most narrators and many authors share no
series or co-author across their books. Evidence alone then leaves one person
in many rows: on the hosted demo, 506 names were held in 2,521 rows, one
author in 14. So the pass of decision 6 ends with the names:

- People of one folded name are one, whatever each is credited as. An author
  who reads their own books, or another's, is one person.
- When a store lists two people of the name (both have ids at one store and
  marketplace), a row without ids could be either of them, so the name joins
  only the rows of each role in which that store lists no two. A narrator and
  a cast member have the same role here: both perform. The evidence of
  decision 6 still joins the others.
- As for all evidence, only works the library vouches for count.

No store's ids are needed, so the rule holds as well for a library without a
store that has them. Series are not joined this way: unrelated series share
short names far more often than people do.

## Consequences

- Two people who share a name become one when no store tells them apart, also
  an author and an unrelated narrator. That is rarer than one person whom
  stores list without ids, and it is the cost of one page for each author and narrator. There is no way to split a
  person yet; a store id that arrives later makes a row of its own.
- Series that share a name stay apart until an author shows they are one.
- Two people of one name who wrote with one co-author become one person. Real
  namesakes do that far more rarely than stores leave out ids.
- Series and contributor rows are no longer unique on `name_key`; lookups
  by name go through the plain `idx_series_name_key` and
  `idx_contributors_name_key` indexes.
- Pages for a series, author or narrator can use the row id, and follow
  `entity_merges` when a merge retired the id they were given.
- The schema change needs a fresh development library
  (`cargo reset --yes`), as every unreleased schema change does.
