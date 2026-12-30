# ADR: A show is read once for the library, and followed by each person

- **Status:** Accepted
- **Date:** 2026-12-28
- **Related:** [Work formats and shared pages](work-formats.md),
  [One page per person](person-pages.md),
  [Free titles come from open stores](open-stores.md),
  [Patron scopes](patron-scopes.md),
  [Event delivery model](event-delivery-model.md)

## Context

A podcast fits none of the ways a title enters the library. Nobody buys it,
there is no account to scan, and a patron does not take it once: they want
what comes out next. A show can also have thousands of episodes, of which
people hear a few.

Podcasts are published as feeds, and a feed is found by its address. Some
addresses are secrets. A publisher that sells a member's show gives each
member an address of their own, and whoever has the address hears what that
member paid for.

Ways considered:

- **One job in the host that reads feeds.** Quick, but the host would parse
  files anyone may have written, and no other kind of show could work the
  same way.
- **A schedule in the plugin.** The plugin has no idea who follows what, and
  it would have to keep the addresses.
- **An account per show.** Scans would then bring episodes in, but every
  episode would be a title of the library, and each patron who follows a
  show would read the feed again.
- **Every episode as a title at once.** A few followed shows would make tens
  of thousands of titles that no one asked for, in every list, search and
  index.

## Decision

### 1. The store lists episodes; the library decides when to ask

A storefront plugin may declare that it lists shows, by its own product ids
(`catalog.episodeListing`) or by an address a patron gives
(`catalog.showAddresses`). It then answers `listEpisodes`: what the show says
of itself, a page of episodes, and how long to wait before asking again. The
host never learns what a feed is.

### 2. One reading per show, a follow per person

A show is one row for the library, whoever follows it, and is read once when
its next check is due. A person's follow says whether they want to be told and
whether they want episodes downloaded. An episode is downloaded when any
follower wants it. When nobody follows a show it is no longer read; the show
and its episodes stay.

These follows are apart from those of a [series or a
person](person-pages.md). Those watch the stores' catalogs and may wish for
books; this one keeps a show coming.

### 3. The wait comes from the show, not from a clock

The plugin works the wait out from the show's own habits, what the feed asks
for and what the site asks for. The host keeps it between 15 minutes and 31
days. A show that cannot be read waits 30 minutes, then twice as long each
time, up to a week. A site that asks to be left alone is, for as long as it
says.

An unchanged feed is answered with a token instead of its text, so most
readings cost one short request.

### 4. An episode becomes a title when it is wanted

The library keeps every episode as a record: its name, date, length and what
the store said of it. Only an episode somebody wants downloaded becomes a
work with a listing and a holding, linked to its show's work, and from then on
it goes through the same acquire job as a book.

### 5. The newest three, then each new one

A new follow downloads the newest three episodes. After that each new episode
is downloaded as it comes out, at the store's pace. An episode is new when it
is unknown and dated no earlier than the newest one the library had, so a feed
that adds old episodes to its end, or gives all of them new ids, does not
start a hundred downloads. One reading downloads and announces at most ten.

A show nobody follows is not read, so the first to follow it again starts as
with a new show: it is read before the answer, the newest three are
downloaded, and what came out in between is kept without being announced.

`library.download_episodes = false` stops all of it: shows are followed and
announced, and nothing is downloaded.

### 6. Every address is a secret

No one can tell for certain which addresses are private, so all are treated
so. An address is sealed like a store password. Pages and the API show the
name of the site and nothing else. It is in no log, job, report or export, and
no file beside the audio has it. An answer that refuses an address does not
repeat it.

A store marks a show as **personal** when it asks not to be listed or its
address looks like one member's. Those are refused for now: an episode of one
would be in a library its other patrons can hear. They need a holder of their
own, which is a later step.

Every address on the way to a feed counts, a temporary redirect's too. A show
that becomes personal after it was followed stops there: the reading keeps
none of its episodes, downloads and announces nothing, and does not take a new
address. What the library already has stays. The show says so (`personal`) and
is tried again later, in case it is open again.

### 7. A show is its address, not its name

A show's id is worked out from its address. Two shows with one name stay two.
A feed can carry an id of its own (a podcast GUID), but any feed can claim any
id, so a claim alone joins nothing.

### 8. The library holds what it follows

A show and its episodes are held through one account the host makes for the
library at that store, with no sign-in. They belong to the library and not to
the first person who added the show, so they stay when that person leaves.
Adding a show takes the **Link store accounts** control and follows the
patron's scope, as taking a [free title](open-stores.md) does.

## Consequences

- Any plugin whose store needs no sign-in can offer shows, and gets the
  schedule, the notifications and the download rule with it. A store with
  accounts brings its shows in with its scans, as Audible does.
- Shows and follows stay in one library. They are not sent to
  [linked libraries](person-state.md), because an address would have to go
  with them.
- Reading a show needs its address, which leaves the library's database only
  for the store's plugin on the same node. A branch that downloads for the
  library cannot fetch an episode. An acquire that covers one, a job for
  everything pending included, waits for a node that holds the database.
- An episode nobody downloaded has no page, place or rating. A page that
  lists a show's episodes reads the records.
- A reading that is stopped between keeping a new episode and queueing its
  download does not queue it again. The episode is listed and can be
  downloaded by hand.
