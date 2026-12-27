# Listening stats

Bookclerk adds up what each patron listened to, what the patrons listened
to together, and what the library holds. This page describes what is
stored, the routes that answer it, and how each number is counted. The
decisions are in the [Listening stats ADR](../adr/listening-stats.md), and
the page that shows the numbers is in the guide: [Stats](../guide/stats.md).
Every route is in the [Web API](api/README.md) reference with example
requests and responses.

## What is stored

| Table | One row per | Holds |
| --- | --- | --- |
| `listening_slots` | Session, person and quarter hour | The edition and the milliseconds heard in that quarter hour |
| `listening_settings` | Person who set something | Their time zone, their goal for the year, and whether they answered the note about sharing |
| `listening_history_reads` | Integration | How far its listening history was read |

The first two belong to one library user and are removed with the user.

**Quarter hours.** Every time zone in use is a whole number of quarter
hours from UTC. A day, an hour or a weekday anywhere is therefore a whole
number of rows, and one history can be counted in any zone.

The rows come from three places:

- **A play session's reports.** Each report adds the time heard since the
  one before.
- **A session an app played offline.** It counts when it was heard, not
  when the app sent it. Sending it again replaces it, unless the library
  already holds more of it: uploads can arrive out of order, and a session
  only grows.
- **A session an integration kept**, such as an Audiobookshelf server's
  (see [Listening history](integrations.md#listening-history)).

> [!NOTE]
> The quarter hours are recorded from the version that added them.
> Listening from before it is not in the totals, unless an integration's
> history brings it in. Finished books from before it do count.

## Routes

| Route | Answers |
| --- | --- |
| `GET /api/stats/me` | The caller's own listening, their goal, their records and their year |
| `GET /api/stats/patrons` | The patrons' listening together: who is listening now, the board, the latest, awards, books read together and the library's year |
| `GET /api/stats/taste` | The patrons whose taste is closest to the caller's, and books others finished that fit it |
| `GET /api/stats/library` | What the library holds, and which of it was played |
| `PATCH /api/stats/settings` | Sets the caller's zone, goal, and answer to the note |
| `PUT /api/stats/goal` | Sets or clears the library's shared goal |

The first three and the settings need a signed-in library user; the operator
token has none and gets `403`. The operator can read the library's stats,
without the part about patrons.

The reads take two query parameters, except for `GET /api/stats/taste`,
which is not about any days:

- `period`: `week` (the last 7 days), `month` (the last 30 days, the
  default), `year` (this calendar year) or `all`.
- `tz`: the reader's zone, such as `Europe/Paris`. Without it, the zone
  they saved is used, and then UTC.

The library's goal is set by the operator, an Owner, or an Administrator
who may set patron limits.

## How things are counted

- **Days** start at midnight in the reader's zone. Runs of days in a row,
  and listening at night, are counted in each patron's own zone, so
  nobody's run breaks at somebody else's midnight.
- **A day counts** from one minute of listening. So does a book.
- **Books finished** count on the day they were finished, in the reader's
  time zone when the moment is known. A finished book with no day counts
  only in `all`.
- **A sitting** is listening with no quarter hour left out.
- **Now** is an open session whose player reported in the last two
  minutes.

## How tastes are compared

`GET /api/stats/taste` works from the
[taste profiles](../internals/discovery.md#the-taste-profile) Discover
keeps, which hold a patron's interests
as directions in the library's embedding space. It answers nothing until
the caller has a profile, which needs an embedding model.

- **How alike** two patrons are: each interest of one is measured against
  the other's profile, on the scale books are matched by, and counts by how
  much of the taste it is. The same is done the other way round. The sum is
  then told as a percent of what the two profiles score against themselves,
  so equal tastes are 100%.
- **What a patron asked** of their interests on **My taste** does not count
  here: it says what they want next, not what they like.
- **Too little to go by**: a patron is compared once at least five books of
  their own stand on their interests and make up at least half of the
  profile's weight. Before that a profile is mostly the household's, and
  all new patrons would look the same. Both profiles must also be in the
  same embedding space; after a change of model, a pair is compared again
  once both are rebuilt.
- **The genre both like** is the one both finished the most books of, at
  least two each. Broad genres are named only when no narrower one will do.
- **Books that fit** are those another patron finished and the caller has
  neither started nor finished, with a taste match of 60% or more.

## Who sees what

Patrons see each other's listening under the same rules as
[their places in a book](playback.md#other-patrons-places), with a switch
of their own:

- `PATCH /api/sharing/library` with `{"stats": false}` turns it off for
  the whole library (`state` is `off`).
- `PATCH /api/sharing/me` with `{"stats": false}` hides the caller
  (`state` is `hidden`). It works both ways: they see nobody and nobody
  sees them. They are left out of the group's totals too.

Both start on. `notice` is true until a patron has answered the note that
says so, which `PATCH /api/stats/settings` with `{"notice_seen": true}`
records.

A few parts have a rule of their own:

- **Places in a book** (the chapter somebody is in, being halfway, and
  books read together) show only when places are shared as well.
- **Reviews** show as `reviewed` among the latest listens only when reviews
  are shared as well. It tells that there is a review, not what it says.
- **Books outside the reader's
  [patron scope](../guide/sharing.md#limit-what-a-patron-sees)** are never
  named, nor are their authors, narrators or genres. The time spent in
  them still counts in the totals.
- **A patron's taste** is told as one percent and at most one genre, taken
  from finished books the reader may see. Their interests, stars and wishes
  are not. The percent itself is worked out from the whole profile.
- **Stars are private.** No answer says how one patron rated a book. A
  book's mean is told only when at least three of the patrons shown rated
  it.

The server applies all of this itself; a page cannot ask for more.
