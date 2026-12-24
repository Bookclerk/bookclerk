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

A player bar appears along the bottom of the screen and stays there while
you move between screens. It has:

- back 30 seconds, play or pause, and forward 30 seconds;
- a timeline you can drag to any place in the book;
- the playback speed, from 0.75× to 3×, which Bookclerk remembers in this
  browser;
- a sleep timer that pauses the book after 5 to 60 minutes;
- an arrow that opens the larger now-playing view, and a cross that stops
  the book and closes the bar.

Only one book plays at a time. Starting another book stops the first and
keeps its place.

### Books in more than one language

Some audiobook files hold a reading in each of several languages. For
such a book the now-playing view has a **Language** menu. Bookclerk
starts in the language you last listened to the book in; for a book you
haven't started, it picks the first of your browser's languages that the
book has, else the book's own language.

When you pick another language, playback goes on from the same point of
the same chapter. If the two languages' chapters don't line up, the new
language starts from the beginning and the view says so; your place in
the other language stays saved until you listen in the new one. If
Bookclerk can't save your place when you switch, the language doesn't
change and the view says so; press play to go on where you were.

## Hear a sample

Open any book, in **Library**, **Discover** or **Wishlist**, and press
**Sample** to hear a few minutes of it. A book the library holds plays 5
minutes from near its start (after a short opening chapter, when it has
one). Otherwise Bookclerk plays the public sample a store that sells the
book offers: Audible, Libro.fm, Chirp and GraphicAudio publish one for
most of their books. A book with no sample to play shows no **Sample**
button.

The sample plays in the player bar, marked **Sample**, so it keeps
playing while you close the book and move between screens. The bar has
back and forward 30 seconds, play or pause, a timeline and a cross that
stops the sample. Your system's media controls (the lock screen, the
desktop's media panel, the keyboard's media keys) show the book's cover,
title and author while it plays.

A sample is only a preview. It does not move your place in the book,
does not mark anything finished and does not change what Discover
suggests. Starting one pauses a book that is playing, and the bar goes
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

Open the now-playing view to keep bookmarks:

1. Type a note if you want one, then press **Add**. The bookmark marks
   the place you are at.
2. Press a bookmark to jump back to it.
3. Press the bin beside a bookmark to remove it.

Bookmarks are yours alone. Other people in the library do not see them.

## Finishing a book

Bookclerk marks a book finished when you reach its last 1%, or its last 30
seconds when the recording is longer than a minute. To finish one early,
open the now-playing view and press **Mark finished**. A finished book leaves the Continue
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
in stay as they are. You can still pick another shelf in the book's
details. If you connected a reading tracker such as Hardcover, the book
moves there too.

## Media keys and the lock screen

While a book is loaded, your device's own media controls work with it:
the play and pause keys on a keyboard or headset, the media panel of your
operating system or browser, and the lock screen of a phone. They show the
book's title, author and cover, and can pause, resume, skip 30 seconds
and move along the timeline.

> [!NOTE]
> Buttons for the previous and next track skip 30 seconds back and
> forward, because many headsets and cars have only those.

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
