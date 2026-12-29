# Listen in the web app

Bookclerk plays the audiobooks it keeps, in your browser, and remembers
where you stopped. Start a book on one device and carry on from the same
place on another.

## Play a book

1. Open **Library**.
2. Press **Play** on a book in the list, or on its cover while you point at
   it, or open the book and press **Play**.

A book shows **Play** once its audio is acquired. If it has several
audio editions, Bookclerk plays the one you listened to last.

The small player appears along the bottom of the screen and stays there
while you move between screens. It has:

- a timeline along its top edge you can drag to any place;
- play or pause, back and forward 30 seconds, and the previous and next
  chapter;
- the [speed](#speed), the [sleep timer](#sleep-timer), a
  [bookmark](#bookmarks) button, the chapters and
  [Up next](#up-next), and the volume;
- a cross that stops the book and closes the player.

A narrow window keeps the tools that don't fit behind **More player
tools** (**…**). A phone held upright shows play and the cross only;
everything else is in the full player.

Press the cover, the title or any empty part of the small player to open
the **full player**. The arrow at its top left, the Escape key and your
browser's Back button close it again. It has an address of its own, so a
reload opens it on the last book you have not finished, paused where you
were.

Only one book plays at a time. Starting another book stops the first and
keeps its place.

### Books in more than one language

Some audiobooks come with a reading in each of several languages. For
such a book the full player's menu (**…**) has a **Language** choice. Bookclerk
starts in the language you last listened to the book in; for a book you
haven't started, it picks the first of your browser's languages that the
book has, else the book's own language.

When you pick another language, playback goes on from the same point of
the same chapter. If the two languages' chapters don't line up, the new
language starts from the beginning and the player says so; your place in
the other language stays saved until you listen in the new one. If
Bookclerk can't save your place when you switch, the language doesn't
change and the player says so; press play to go on where you were.

### Chapters and the timeline

The timeline shows the chapter you are in. To see the whole book, open
the full player's menu (**…**) and set **Timeline shows** to **Whole
book**. Both players follow the choice. The whole book has a mark at the
start of each chapter.

Your bookmarks stand above the timeline as flags; press one to go there.
The full player lists the chapters beside the controls, or behind the
chapter's name on a small screen. Press a chapter to play it.

The menu also has **Skip by**, for skips of 10, 15, 30 or 60 seconds, and
leads to the page of the book, its series and its author.

### Find your place again

After you change chapter, use a bookmark or move along the timeline, the
full player offers **Back to** where you were. The **History** list has
those places too, with where you stopped each time before, on any of your
devices. Press one to go there.

### Speed

Pick a speed, or press minus and plus to change it by 0.05×, from 0.5× to
3×. Bookclerk remembers it in this browser. The time left shown for
the book is at your speed.

### Sleep timer

The timer pauses the book at the end of this chapter, after more chapters
(press plus), or after 5 to 60 minutes. While it counts minutes, **5 more
minutes** puts it off. If you change the language and its chapters differ, the timer
goes on with the time it had left. If you fell asleep before it stopped the book, look
in **History** for an earlier place.

### Captions

A book your library has [transcribed](../server/media.md#transcripts) in
full can show what is being said. Open the full player's menu (**…**) and
tick **Captions**; the lines appear under the title and follow the book as
it plays, at any speed. Bookclerk remembers the choice in this browser, so
every book that has captions shows them until you untick it.

The menu has no **Captions** row for a book without a full transcript, or
while you listen in another language than the one that was transcribed.

> [!NOTE]
> Captions are what a speech model heard. Names are sometimes spelled
> wrong.

## Up next

**Up next** is your own list of books to play. Press **Play next** on a
book's page to put it at the front. In the player's **Up
next** list you can move books, take them out, and press one to play it
now. The list is kept on the server, so it is the same on every device.

When a book ends, the first one in the list whose audio is on the server
starts; the others keep their place. Nothing starts when the sleep timer
stopped the book, or when you moved to its end yourself. Clear **Go on to
the next book when this one ends** to always stop at the end.

When the book is in a series, the list also shows the next one in it. If
your library lacks that book, you can hear its sample or add it to your
wishlist from there.

## Other patrons in the book

When other people of your library are in the same book, their faces stand
under the timeline, and the **Patrons** list says which chapter each one
is in. One line tells you what is safe to talk about with everyone, such
as "Safe to discuss with everyone: chapters 1 to 6". Chapters are only
numbered there, because a name can give the story away.

To hide your own place, turn off **Share my place too** in that list. You
then don't see the others' places either. See
[Other patrons' places](../server/playback.md#other-patrons-places) for
who is listed and the switch for the whole library.

## Hear a sample

Open any book, in **Library**, **Discover** or **Wishlist**, and press
**Sample** to hear a few minutes of it. A book the library holds plays 5
minutes from near its start (after a short opening chapter, when it has
one). Otherwise Bookclerk plays the public sample a store that sells the
book offers: Audible, Libro.fm, Chirp and GraphicAudio publish one for
most of their books, and LibriVox plays a book's first section. A book with no sample to play shows no **Sample**
button.

The sample plays in the small player, with the book's author, its
narrator and a **Sample** badge, so it keeps playing while you close the
book and move between screens. It has back and forward 30 seconds, play or
pause, a timeline, **Book details**, which opens the book's page, and a
cross that stops the sample. The full player has **Book details** too (on
a phone, only there), with the book's best price and **Add to wishlist**
when your library lacks the book. Your system's media controls (the lock screen, the
desktop's media panel, the keyboard's media keys) show the book's cover,
title and author while it plays.

A sample is only a preview. It does not move your place in the book,
does not mark anything finished and does not change what Discover
suggests. Starting one pauses a book that is playing, and the player goes
back to that book when you stop the sample. Starting the book again puts
the sample away.

## Continue listening

Books you are part way through appear on the **Continue listening** shelf
at the top of the Library's **Shelves**, most recent first, each with a bar
showing how far you are and the time left at your speed. Press one to carry
on.

The shelf hides while you search or filter the Library. In **Covers** and
**List**, press **Listening** beside the search: it keeps the books you are
part way through, here or in an app that reports your listening, that also
match your search and other filters.

## Bookmarks

1. Press the bookmark button in either player. The bookmark marks the
   place you were at when you pressed it.
2. Type a note if you want one, then press **Save bookmark**.
3. To go to a bookmark, press its flag on the timeline or its row in the
   **Bookmarks** list. The list also changes a note (the pencil) and
   removes a bookmark (the cross).

In a book with more than one language, a bookmark moves to the same point
of the same chapter when you change the language. If the two languages'
chapters don't line up, it shows only in the language you made it in.

Bookmarks are yours alone. Other people in the library do not see them.

## Finishing a book

Bookclerk marks a book finished when you reach its last 1%, or its last 30
seconds when the recording is longer than a minute. To finish one early,
open the full player's menu (**…**) and press **Mark finished**. A finished book leaves the Continue
listening shelf and counts as finished everywhere else in Bookclerk, such
as the **My progress** filter.

To listen again, press **Play**: a finished book starts from the
beginning.

## Your shelves follow along

You don't have to move a book between shelves yourself:

- After a minute of listening, it goes on **Reading**, with the day you
  started listening.
- When you finish it, it goes on **Read**, with the day you finished.

Playing a book you already read leaves it on **Read**, and days you typed
in stay as they are. You can still pick another shelf on the book's
page. If you connected a reading tracker such as Hardcover, the book
moves there too.

## Media keys and the lock screen

While a book is loaded, your device's own media controls work with it:
the play and pause keys on a keyboard or headset, the media panel of your
operating system or browser, and the lock screen of a phone. They show the
book's title, author and cover, and can pause, resume, skip back
and forward and move along the timeline.

> [!NOTE]
> Buttons for the previous and next track skip back and forward by the
> length you chose under **Skip by**, because many headsets and cars have only those.

In the desktop window the book plays through the window itself, so the
system's media controls name Bookclerk. They don't show the cover there
yet.

## Where your place is kept

Your place is kept on the server. The other patrons of your library may be
told how far you are in a book you have started, by chapter number, unless
you or the library turns that off (see
[Other patrons' places](../server/playback.md#other-patrons-places)); your
bookmarks are yours alone. The player reports your place
every 15 seconds while playing, when you pause, and when you close the
page, so another device is usually no more than 15 seconds behind. It can
be further behind when a report did not reach the server, for example
while the connection was down.

When your store account keeps your place too, Bookclerk keeps the two in
step (see [Keep your place in step with the store](stores.md#keep-your-place-in-step-with-the-store)).

## If a book does not play

- **"This book cannot be played from this server."** The book is not
  acquired, or its files are kept by another computer of the library.
  Acquire it, or listen from the computer that keeps it.
- **"The browser blocked playback. Press play again."** Some browsers
  refuse to start sound unless you have just pressed something. Press
  play once more.
- **"This book could not be played."** Your browser may not support the
  file's format. Bookclerk sends the file as it is stored and does not
  convert it while playing. MP3 files, and M4B files holding AAC audio
  (which is what almost every M4B holds), play in every current browser.
  An M4B is a wrapper, though, and one holding another kind of audio,
  such as Apple Lossless, plays only in browsers that support that kind.
- **There is no Play button.** The operator account is not a person in
  the library and has nothing to play as. Sign in as yourself. In the
  desktop window you keep listening as yourself while you are elevated.

## Next steps

- [The web app](web-app.md): the other screens.
- [Where your books go](where-books-go.md): where the files you listen to
  are stored.
