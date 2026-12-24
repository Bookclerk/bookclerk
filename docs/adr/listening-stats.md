# ADR: Listening stats are counted from quarter hours

- **Status:** Accepted (decisions made with the maintainer on 2026-12-23)
- **Date:** 2026-12-23
- **Related:** [Playback](playback.md),
  [Patron scopes and linked sign-in](patron-scopes.md),
  [Player API](player-api.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

The library keeps every stretch of listening in `playback_sessions`, but
only the time it added up to. A session that runs past midnight, or is
paused for hours, cannot be split between days afterwards. The one route
that added listening up, for player apps, read the latest 1,000 sessions
and counted days in UTC.

A Stats page needs totals over the whole history, in the reader's own
time zone, for one patron and for all of them. It shows patrons each
other's listening, so it also needs rules about who may see whose. Much of
a library's history may be on an Audiobookshelf server.

SQL-v1 has no date functions, so the database cannot group by a local day.

## Decision

1. **Listening is stored by quarter hour.** `listening_slots` has one row
   per session, person and quarter hour, with the milliseconds heard.
   Every zone in use is a whole number of quarter hours from UTC, so any
   local day, hour or weekday is a whole number of rows. The database adds
   rows up by slot and the host groups them into days.
2. **Nothing older is made up.** A session from before this has a start,
   an end and a total. Spreading the total over it would put hours on days
   nobody listened. Those sessions stay out of the totals.
3. **A session kept elsewhere is written as a whole.** A session an app
   played offline, or a server kept, carries its keeper's id. Reporting it
   again replaces its rows, so nothing is counted twice. An app's shorter
   report never replaces a longer one, because its uploads can arrive out
   of order.
4. **An integration hands its history over through its plugin.**
   `RemoteLibrary.listeningSessions` answers pages behind a cursor the
   plugin writes and the host keeps. The host has no code for any one
   server. The history is read again from the start when somebody is
   linked, and weekly, because a session is stored only when its listener
   and its book are both known.
5. **The stats switch is a kind on the sharing document.** It sits beside
   the one for places in a book, for the library and for each patron, and
   starts on. Hiding is mutual, and leaves a patron out of the group's
   totals too: a total of two people minus your own is the other's.
6. **The server applies every rule.** Switches, choices and patron scopes
   are checked where the answer is made. Time heard in a book the reader
   may not see counts, and the book is not named.
7. **Stars stay private.** A mean is told from three ratings on.

## Consequences

- An hour of listening is four or five small rows. A patron who listens
  two hours a day adds about 3,000 rows a year.
- A day is right in any zone, including after a patron moves.
- The page starts nearly empty on a library that only ever used the
  built-in player, and says so by its dates.
- A plugin for another server fills the page by implementing one method.
- Playback speed is not stored, so "time saved" cannot be shown.
