# Playback reference

Bookclerk can play the audiobooks it keeps. This page describes the
playback core the daemon serves: what it stores, the routes a player
calls and the rules behind them. The decisions are in the
[Playback ADR](../adr/playback.md); every route is in the
[Web API](api/README.md) reference with example requests and responses.

> [!NOTE]
> The web app's player and the desktop window's player use this core
> (see [Listen in the web app](../guide/listening.md)). Phone and car
> apps reach it through the [player API](player-apps.md).

## What is stored

| Table               | One row per          | Holds                                                                                    |
| ------------------- | -------------------- | ---------------------------------------------------------------------------------------- |
| `edition_progress` | Person and edition   | Position, the language it was measured in, the runtime the player reported, finished flag and times |
| `playback_furthest` | Person, edition and language | The furthest place heard, which only rises                                              |
| `playback_sessions` | Stretch of listening | The edition, the language it plays, the player's kind and name, where it started and stopped, and time listened |
| `bookmarks`         | Marked place         | Position, the language it was measured in, and a note                                    |
| `playback_queue`    | Person and book      | The books they put up next, in order, at most 50                                         |
| `patron_sharing`    | Person who chose     | Whether they show the other patrons their place in a book, the reviews they wrote, and their [listening](stats.md) |

All six belong to one library user and are removed with the user. The
time heard is also kept by quarter hour, for the [stats](stats.md).
Finishing an edition also marks its work finished for that person, and
listening moves the work through their shelves (see
[Rules worth knowing](#rules-worth-knowing)).
Progress imported from other servers stays in `listening_progress`.

## Routes

Every route needs a signed-in library user. The operator token has no
user and gets `403`. An edition outside the caller's
[patron scope](../guide/sharing.md#limit-what-a-patron-sees) is `404`.
The **Download**
[control](../guide/sharing.md#limit-what-a-patron-may-do) does not apply
to playing: it stops taking copies to keep, and a patron who can see a
book may listen to it.

| Route                                               | Purpose                                                                                                      |
| --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| `GET /api/library/editions/{id}/playback`           | Whether this server can play the edition for the caller, its tracks and chapters, and the caller's progress and bookmarks |
| `GET /api/library/editions/{id}/patrons`            | How far the caller and the other patrons are in the book (see [Other patrons' places](#other-patrons-places)) |
| `GET /api/library/editions/{id}/history`            | Where the caller stopped in earlier sessions, the latest first (at most 30), on the timeline that plays now  |
| `GET`, `PUT /api/playback/queue`                    | The books the caller put up next; a `PUT` replaces the whole list                                            |
| `GET /api/sharing`, `PATCH /api/sharing/me`         | Whether places, written reviews and listening are shown, and the caller's own choices |
| `POST /api/playback/sessions`                       | Open a play session: tracks with stream paths, and where to start                                            |
| `POST /api/playback/sessions/{id}/sync`             | Report the position while playing                                                                            |
| `POST /api/playback/sessions/{id}/close`            | Send the last report and end the session                                                                     |
| `GET /api/playback/sessions/{id}/tracks/{index}`    | One track's bytes, whole or by `Range`                                                                       |
| `GET /api/playback/sessions/{id}/tracks/{index}/captions` | The track's captions as WebVTT, when it has a transcript (see [Captions and an ebook](#captions-and-an-ebook)) |
| `GET /api/library/editions/{id}/ebook`              | The edition as an EPUB made from its transcript                                                              |
| `GET /api/playback/progress`                        | The caller's progress, most recent first                                                                     |
| `PUT`, `DELETE /api/playback/progress/{edition_id}` | Set or forget the caller's progress                                                                          |
| `GET`, `POST /api/library/editions/{id}/bookmarks`  | List or add the caller's bookmarks in an edition                                                             |
| `PUT`, `DELETE /api/playback/bookmarks/{id}`        | Change or remove one                                                                                         |

A book's **sample** (`GET /api/library/editions/{id}/sample`) follows
the same rights check but is not playback: it opens no session, changes
no progress and publishes no event. A copy in several languages is sampled
in the language the listener's position is in, else the edition's own. See
[Book samples](../adr/book-samples.md).

## How a player uses them

1. Read the manifest. `playable` is true when this server has a
   destination holding the edition's audio and the caller may hear it.
2. Open a session with the edition's id. The answer lists the tracks in
   play order, each with a `path`, and `position_ms`: the caller's saved
   position, or 0 when they have none or had finished the edition.
3. Play each track's `path`. The route answers `Range` requests, so a
   browser's `<audio>` element can seek. The session cookie signs the
   request; no token goes in the URL.
4. Send `sync` every few seconds with `position_ms`, and `listened_ms`
   since the last report.
5. Send `close` when playback stops.

Positions are milliseconds on the edition's whole timeline, across all
of its tracks.

## Captions and an ebook

A book with a [transcript](media.md#transcripts) of the whole recording
can be read as well as heard. Both forms are made from the transcript
files when they are asked for; nothing more is stored.

- **Captions.** A track of a session has a `captions` path beside its
  `path` when its file was transcribed whole. The route answers WebVTT
  (`text/vtt`) timed from the start of that track, which a browser's
  `<track kind="captions">` element shows. It runs the same checks as
  the track's audio, so a session that no longer streams shows no text
  either. A cue holds at most two lines of 42 characters and stays up
  seven seconds at most; a new cue starts at a pause.
  A transcript stored while the book plays changes the copy's files, so
  the session ends (`409 session_ended`) and the one the player opens in
  its place lists the captions. The web player reads the file itself and
  shows the lines in its full view when the listener
  [turns captions on](../guide/listening.md#captions); it asks for no
  captions until then.
- **Ebook.** `GET /api/library/editions/{id}/ebook` answers an EPUB 3
  file (`application/epub+zip`) of the copy a session would play: one
  chapter for each chapter the audiobook plays, holding what is said in
  it as paragraphs, with the edition's title and its work's authors. It
  holds text alone, no audio and no cover. The caller must be able to
  play the edition here, and the **Download**
  [control](../guide/sharing.md#limit-what-a-patron-may-do) must be on
  for them (`403 downloads_off` otherwise), because the file is a copy to
  keep.

Both answer `404` (`no_captions`, `no_ebook`) for a book that was only
sampled, and for a session or request in another language of a file
than its default one: the transcript is of the default reading. Both
send an `ETag` that changes when the transcript is made again (the
ebook's also when its chapters, title or authors change) and answer `304`
to `If-None-Match`.

> [!NOTE]
> The text is what a speech model heard. Names are sometimes spelled
> wrong and there is no formatting beyond paragraphs; it is a reading
> aid, not the published text.

## Books in several languages

An MP4 can hold a reading per language, and an MP3 or Opus copy of such a
delivery is written
[once per language](output.md#one-file-per-language) (see the
[Audio streams ADR](../adr/audio-streams.md)). Bookclerk keeps every one,
and plays one language at a time:

- The manifest's `languages` lists the languages the copy on this server
  reads in, the default first, when one of its files holds more than one
  reading or the copy was written once per language; it is empty
  otherwise. `language` names the one a session
  would play, and `duration_ms` and `chapters` describe that language.
  Add `?language=es` to read another language's running time and
  chapters.
- A session plays the first of these that the copy holds: the
  `language` the body asks for, the language the caller's position was
  measured in, the body's `preferred_languages` (a browser's
  `navigator.languages`, at most 8), the edition's own language, then the
  file's default stream. The answer names it in `language`.
- Where the copy was written once per language, a session lists and
  streams the files of its own language, as they are stored.
- Each track of a session in a file of several languages is served as a
  file of its own holding
  that language's audio track alone: the file's header rebuilt around the
  one track, followed by the span of the stored file that holds its
  samples. The confined media worker builds the header on the first
  request; the server keeps it under `cache/stream-views/` (at most
  512 MiB, oldest first out) and reads only the bytes each `Range`
  request asks for. A file with one stream is served as it is stored.
  When no header can be built, the whole file is served and plays its
  default stream.
- A position also belongs to the copy it was measured on. When a player
  opens a copy that leaves out more or less of the store's opening
  (Audible's brand intro, trimmed on one destination and not on another),
  or an acquire replaces the audio with such a copy, the saved position
  moves by the difference, so it stays at the same place in the
  recording (or at the new audio's end, when that part was cut), and the
  runtime the player reported for the old audio is forgotten. A position
  reported or set on such a copy forgets it too, unless it comes with a
  runtime of its own. A session played offline is taken as played on the
  copy this server plays now, which is the one it hands apps to download:
  the app does not say which file it had. When that copy was replaced
  with one cut differently between the download and the upload, the
  position is off by the difference.
- A position records the language it was measured in (`language` in a
  progress row); one recorded before languages were kept was measured on
  the default stream, and opening a session in a language labels it with
  that stream's language. When that stream names no language either, the
  position's timeline is unknown: a session in a chosen language starts
  at the beginning, and `moved_from.language` is null. A session in
  another language starts at the same
  point of the same chapter (the same fraction of the way through it)
  when both languages have chapter lists of the same length; otherwise it
  starts at the beginning. Either way the answer's `moved_from` says
  where the caller was, and whether `position_ms` is that place
  (`mapped`). A position in another language, or in none, is replaced
  only by a report of a session that has been listened to (`listened_ms`
  above zero) or when it is at the start: a session opened in a language
  and closed unheard leaves the stored place as it was. A report that states no running time keeps the
  stored one only when it was measured in the same language.
- A bookmark records the language it was marked in too. A player may name
  it (`language` in the body); left out, it is the language of the
  caller's newest open session of the edition, else the one a new session
  would play. The manifest and the bookmark list (`?language=es` as
  above) give each bookmark's place in the language they describe, moved
  by chapter as a position is. A bookmark with no matching place there is
  left out of that list, not removed: it shows again in its own language.
  The answer to a `PUT` gives the place in the language the body names,
  or where it was marked when it has no place there. Changing only the
  note leaves the stored place and language alone. A bookmark that names
  no language (its copy had one) stays at the same time in every language.
- Chapters are kept per language. A store's, a provider's and an
  Administrator's chapters belong to the edition's own language. A
  delivered or uploaded copy of one file whose streams each name a
  chapter track claims each reading's list in that reading's language:
  the one in the edition's language (the listing's, else the file's
  default stream's) is the edition's own, whichever track the file names
  first. A copy in several files claims only its file-wide list. Each
  language resolves its own list, and a language with none plays without
  chapters, never with another language's timings. A copy whose running
  time in the language played is off that language's list plays its own
  file's list in the same language, never another language's.

The web player shows a language menu in its now-playing view when a book
has more than one language. Of the files that hold several languages,
only an MP4 is served one language at a time; a copy with a Matroska or WebM file of several streams plays that
file's default stream and offers no language to pick. Picking one closes the session and opens one
in that language from the same place; a paused book stays paused, and a
sleep timer keeps running. The [player apps](player-apps.md) have no
picker: `/player` plays the language the patron last listened in, else
the edition's own, with that language's files, track lengths and chapters, and
starts from the same chapter when the position was measured in another.
Apps name a bookmark by its time, so each is listed at its time in the
language the app plays, and is changed or removed by that time. That is
a language the copy on this server holds, which may not be the one the
patron last listened in elsewhere.
Each track's `contentUrl` names that language
(`/api/items/{id}/file/{ino}/{language}`), so every range an app asks
for comes from the stream its session was planned for, even when the
patron, or another app, listens in another language meanwhile. A
download from `/player` keeps every stream.

## Rules worth knowing

- **Tracks** are the edition's primary audio file and its parts.
  Per-chapter files, covers and documents are not tracks.
- **Finished** means the position reached the last 1 percent of the
  runtime, or its last 30 seconds for a recording over a minute. A report
  without a runtime uses the one already stored for the same audio,
  including one another report stored a moment before.
- **Shelves follow listening.** The report that brings a session to one
  minute of listening puts the work on *reading* and records the day the
  person started, when it was on no shelf, *want to read* or *did not
  finish*. Reaching the end puts it on *read* and records the day they
  finished. A finished work, or one on *read*, stays there when it is
  played again, and a day already recorded is kept. Setting progress
  outright moves no book to *reading*, and marking a book finished that way
  records a day only when it was on *reading*. Days are in the server's
  time zone (`TZ` on Linux, macOS and in containers).
- **A session stops streaming** when it is closed, when it has not
  reported for 24 hours, when the caller may no longer see the edition,
  or when the edition's files change. Stream requests to a session that
  stopped get `409` with `session_ended`, as does a report to a closed
  session; the player opens a new session. Turning a member's Download
  control off does not end a session: it does not cover listening.
- **A session streams from the server that opened it.** Another server
  on the same library answers `421`.
- **Limits:** a position or runtime is at most sixty days, a session
  lists at most 512 tracks, and a person keeps at most 200 bookmarks in
  one edition. A bookmark's note is at most 200 bytes with no control
  characters, and a player's name is kept to 64 bytes.
- **Languages** in a session or bookmark body: `language` is 2 or 3 lowercase
  letters, as the manifest gives them; `preferred_languages` holds at most
  8 tags of at most 35 bytes, and one the library does not recognize is
  skipped.
- **Request bodies** are JSON objects with only the documented fields.
  One out of range gets `400`; one of another shape gets `422`. A
  report (`sync` or `close`) is at most 1024 bytes and every other body
  at most 4096 bytes; a longer one gets `413`.
- **Time listened** in a session is the sum of what its reports carry,
  so reports that overlap all count. The [stats](stats.md) count each
  report in the quarter hours before it.
- **Cross-site requests** are refused like every other cookie-signed
  write: `POST`, `PUT` and `DELETE` need the app's own `Origin`.

## Other patrons' places

`GET /api/library/editions/{id}/patrons` answers how far the patrons of
the library are in a book, so people can tell what they may talk about
without giving the story away. It is worked out from the **furthest place
heard**, not the current position:

- It only rises. Going back, or starting a finished book again, leaves
  it.
- Skipping ahead raises it once a minute has been heard from there.
  Small skips while listening count as listening on, up to a minute in
  all.
- Setting progress by hand, or marking a book finished, does not move
  it.
- A minute or more listened to offline moves it, when that much
  listening could have led there from the furthest place before.
- A linked library sends its own furthest place beside the position. A
  store account's place counts as heard, because the store does not say
  how the patron got there.
- Each language of an edition has its own, since each has its own
  timeline. The answer takes the one that is furthest in the story.

The answer lists the other patrons furthest first, with `you` for the
caller. Each place has the number of the chapter, counted from 1,
`chapters_heard`, and a position on the timeline of the edition in the
path (add `?language=es` for another language of it). `safe_chapters` is
how many chapters the caller and everybody listed with a place have heard
to the end. Chapters are only numbered, never named, because a name can
give the story away. When the length of a book is unknown, its last
chapter counts as heard only by those who finished it.

A patron is named by their display name. One without a display name is
listed with a null name; their sign-in name is not told to others.

**Who is listed.** Active patrons whose furthest place is at least a
minute into the recording, in any edition of the book, or who have
finished it. The playing speed does not matter. Nobody is listed when:

- the library's switch is off (`enabled` is false): an Owner, an
  Administrator who may set patron limits, or the operator turns it with
  `PATCH /api/sharing/library` and `{"places": false}`;
- the caller hides their own place (`sharing` is false), with
  `PATCH /api/sharing/me`.

`{"stats": false}` on the same two routes does this for
[listening stats](stats.md#who-sees-what), on its own.

Both start on. A patron who hides their place is in nobody's answer.
The server leaves people out itself, and a book outside the caller's
patron scope is `404` as everywhere else.

**Other editions.** A place in another edition is moved to the same point
of the same chapter. That needs two recordings that tell the same book,
in the same number of chapters. An abridged or dramatised edition does
not line up with a full reading, nor do two different abridged ones. Such
a patron is listed with `comparable` false and no chapter, and does not
count toward `safe_chapters`. Someone who finished any edition has
finished the book.

A place heard in another language is matched by chapter in the same way.
It is not comparable when the library has no chapters for that language,
or does not know which language the edition's own chapters are in.

## Books up next

`GET /api/playback/queue` answers the books the caller put up next, the
next one first, as the library lists them. `PUT` takes
`{"works": ["<work id>", …]}` and replaces the list; adding, moving and
removing a book all send the whole list. A list holds at most 50 books,
each once.

A book the library does not hold, or that is outside the caller's patron
scope, is left out of the stored list and of the answer. Nothing on the
server starts the next book: the web app's player takes the first one out
of the list and plays it when a book ends.

## Sharing reviews

A patron's written review, with the stars they gave, is shown to the other
patrons on the book's page (`GET /api/works/{work_id}/reviews`). It is
shared the way places are:

- the library's switch, `PATCH /api/sharing/library` with
  `{"reviews": false}`, hides everybody's (**Settings → What patrons can
  do**);
- a patron's own choice, `PATCH /api/sharing/me` with `{"reviews": false}`,
  hides theirs from the others and the others' from them. The review form
  on a book's page offers it, and so does **Settings → Your account**.

Both start on, so reviews written earlier are shown too. The server leaves
the reviews out itself, and the page says who can read what you write. The
two choices are independent of places: a patron can hide one and show the
other. Stars without a review are never shared.

## The desktop window

The desktop window's custom scheme carries no `Range` requests, so its
page can't stream a track to an `<audio>` element. The window has its own
player instead, and the web app's player drives it in place of an audio
element:

1. The page opens the session and reports progress through the same
   routes as in a browser.
2. To play a track, the page hands its `path` to the window. The host
   reads the track through that same stream route, in process, one
   `Range` request per block, so each block gets the same checks: an
   open session, this server, the patron scope and the files.
3. A confined media worker decodes the blocks (see
   [Audio for the desktop player](media.md#audio-for-the-desktop-player)).
   The window changes the speed (0.5× to 3×) without changing the pitch,
   converts the sample rate, and plays through the system's default
   output device.
4. The system's media controls show the book and its position and send
   their buttons back to the page: MPRIS on Linux, the media overlay on
   Windows and Now Playing on macOS.

The window listens as the patron it is signed in as. While that patron
is elevated to the operator, or impersonating someone from the
elevation, the window still keeps their own listening state, because it
is the person at the computer who is listening. Before the library has
an Owner the window is the operator and has nothing to play as.

## Chapters

Chapters belong to the edition and are kept in the database, so every
player and every stored copy shows the same list. Each source that knows
an edition's chapters adds a claim, and the library chooses the list it
plays (decisions in the [Edition chapters ADR](../adr/edition-chapters.md)):

1. A claim an Administrator pinned.
2. An Administrator's own edit. An empty edit clears the chapters on
   purpose.
3. Otherwise the best machine source, best first: Bookclerk's chapters
   aligned to the audio during acquire; a metadata provider's chapters
   with exact starts; the store's chapters; a file's chapters; a provider's
   estimated chapters; store markers of unknown kind; store track markers;
   one chapter per delivered part.

A storefront says whether its markers are chapters or tracks
(`chapterKind` in the [Plugin ABI](../plugins/abi.md)), so a store's
track list never outranks a book's real chapters.

| Route | Who | Purpose |
| --- | --- | --- |
| `GET /api/library/editions/{id}/chapters` | Anyone who may see the edition | The chapters it plays, in pre-order with depths, and where they came from |
| `GET /api/library/editions/{id}/chapters/claims` | Administrator | Every source's list in the edition's own language, and which one plays |
| `PUT /api/library/editions/{id}/chapters` | Administrator | Set the chapters by hand; `{"chapters": []}` clears them |
| `DELETE /api/library/editions/{id}/chapters` | Administrator | Remove the edit, so the best remaining source plays again |
| `PUT`, `DELETE /api/library/editions/{id}/chapters/pin` | Administrator | Pin one source's list, or remove the pin |
| `POST /api/library/editions/{id}/chapters/realign` | Administrator | Ask the metadata providers for the chapters again and align them to a stored copy (`202` with the job's id) |
| `GET /api/library/editions/{id}/transcript` | Administrator | What the library has of the edition's [transcript](media.md#transcripts): the mode, model, words and how much was listened to |
| `POST /api/library/editions/{id}/transcript` | Administrator | Transcribe the edition's stored copy on this node now (`202` with the job's id) |
| `POST /api/library/editions/{id}/transcript/full` | Administrator | Ask for the whole book's text, then transcribe it now (`202` with the job's id) |

"Administrator" here means the operator, an Owner or an Administrator, as
for every other metadata edit; an Owner can stop one Administrator
changing chapters with the **Fix the catalog** switch (see
[Sharing](../guide/sharing.md)), which leaves the claims readable. An edit is checked strictly and stored
exactly as sent: at most 2,000 chapters, each title 1 to 512 bytes with no
control character and no leading or trailing space, starts that never go
back and are at most 60 days in, and each depth (0 to 7) at most one
deeper than the chapter above. A body that breaks a rule gets `400`, one
over 2 MiB gets `413`.

When the list an edition plays changes, the host emits `edition_updated`
with `fields: ["chapters"]`. Media files keep the chapters they were
written with.

Players read the list from the database:

- The playback manifest's `chapters` holds it in pre-order, each chapter
  with its depth and an `end_ms` at the next chapter's start (the last
  ends at the runtime). The web player shows the chapter playing, lists
  the chapters and skips to the previous or next one.
- The [player apps](player-apps.md) at `/player` get the same list
  flattened, as Audiobookshelf answers: an expanded item's
  `media.chapters` and a play session's `chapters`, in seconds.

A list is only true on the timeline it was measured on. Each claim keeps
that running time, and an acquired or uploaded copy records the chapters its
own files carry as a claim of their own. When the copy a player is given runs more
than 2 seconds longer or shorter than the list's timeline, and its files
carry chapters, the manifest and `/player` serve the copy's own chapters
instead. An acquired copy's chapters are the ones the acquire read from
the store's files, used when they were measured within 2 seconds of the
copy's running time. A copy whose files were never probed, or that
carries no chapters, keeps the edition's list.

### Checking a copy against the edition

When an acquire or an upload stores a copy, the host compares what its
files carry with what the edition expects (decisions 5 and 6 of the
[Audio streams ADR](../adr/audio-streams.md)):

| Check | Mismatch when |
| --- | --- |
| Running time | It is off by more than 2% and more than 60 seconds from every running time the store or a provider listed |
| Chapter layout | Fewer than half of the chapter starts lie within 2 seconds of an expected list's, and the counts differ by more than 2 |
| Chapter titles | Fewer than half of the titles match in order, when both lists carry real titles |
| Language | The files' language differs from the edition's (two-letter codes only) |
| Cover | The embedded cover's fingerprint is more than 20 bits from the store's cover |

A check passes when any expected source agrees with it, and is skipped when
either side is missing. An upload has no store listing to compare with,
so its chapters are recorded as a claim but not checked: an upload is
checked on its running time, language and cover. The copy's verdict is `consistent`, `inconclusive`
(nothing could be compared) or `mismatch`. A mismatch never fails the
acquire or the upload: it keeps the copy and flags the edition for review.
A cover embedded in the files is also recorded as a `cover` claim of the
copy.

| Route | Who | Purpose |
| --- | --- | --- |
| `GET /api/library/editions/{id}/evidence` | Administrator | Each copy's checks and the covers its files carry |
| `GET /api/library/evidence/review?limit=` | Administrator | Mismatches nobody has reviewed, newest first (1 to 200, default 50) |
| `POST /api/library/editions/{id}/evidence/reviewed` | Administrator | Mark the edition's mismatches reviewed; a later mismatch with other reasons flags it again, and a consistent check clears the mark without a flag |

### Aligning chapters to a copy

An acquire aligns a metadata provider's chapters to the audio while it
holds it. A copy that arrived another way is aligned by a `chapter_align`
job, which an upload naming an ASIN queues once its files are stored and
an Administrator queues with **Re-align chapters** in the book's details
(or `POST /api/library/editions/{id}/chapters/realign`). One edition has
at most one such job waiting; asking again returns it. An edition with no
ASIN gets `409`.

The job:

1. Asks the metadata providers for the edition's chapters by its ASIN.
2. Places the provider's chapters on the first local destination copy with
   known running times. A copy as long as the provider's full runtime keeps
   the brand intro and outro. Other copies have the intro removed from the
   starts and the outro's chapters dropped. The destination's chapter title
   options apply.
3. Reserves scratch space under the download cache and reads only files
   containing a chapter start inside the file. A missing layout needs no
   audio transfer. When the provider supplies a duration, the copy must
   match its branded or unbranded runtime within the aligner's 2% window
   or 250 ms measurement tolerance.
4. Snaps each chapter start to where its title is spoken in the file it
   falls in, and records the provider's list and the aligned list as
   claims. The aligned list plays unless a pin or an edit says otherwise.

An edition with no stored copy here, or no provider list, finishes with
nothing recorded.

## Events and live updates

Plugins can consume three host events (see
[Reading events](../plugins/abi.md#reading-events)): `progress_started`
when a session opens, `progress_updated` when one closes or progress is
set outright, and `progress_finished` when an edition is finished.
Periodic sync reports publish nothing.

The web app's live socket has a `playback` topic. It moves when a session
opens or closes, an edition is finished, progress is set outright, a book
is marked finished or not finished, or a bookmark changes.
