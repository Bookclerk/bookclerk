# Stores

Bookclerk works with four audiobook stores today, and with LibriVox, whose
books are free. It can also follow podcasts. Each store you connect adds the books you bought there to
your one library.

| Store | How you sign in | What you get |
| --- | --- | --- |
| Audible | Amazon sign-in in your browser | Your Audible library, downloaded as audiobook files |
| Libro.fm | Your Libro.fm email and password | Your Libro.fm library, as M4B files or the store's ZIP |
| Chirp | Your Chirp email and password | Your Chirp purchases |
| GraphicAudio | Your GraphicAudio email and password | Your GraphicAudio purchases |
| LibriVox | No sign-in | Free public domain books, one at a time, as you add them |
| Podcasts | No sign-in | The newest episodes of each show you follow, then each new one |

## Connect a store

Each person connects their own store accounts, on the **Accounts** page.

1. Under **Add a bookstore**, choose **Connect** next to the store.
2. Sign in:
   - For **Audible**, you go to Amazon's own sign-in page. Enter your
     two-step verification code there if Amazon asks for one.
   - For the other stores, type your email and password for that store.
3. The store appears under **Connected** by itself once the sign-in is
   done. Bookclerk then reads the list of books you own there, and they
   show up in the library shortly after.

In the desktop app, the Audible sign-in opens in your browser. When it is
done, choose **Back to Bookclerk** to return to the app.

If this computer is a clerk (it signed in to a library with a library
card), **Accounts** shows **Stores on** *library* instead. **Connect** works
the same way there: the library keeps the account and gets your books.

If a store is missing from Accounts, the operator has not turned it on yet.
See [Turn on your stores](getting-started.md#4-turn-on-your-stores).

## Check for new books

Each card under **Connected** says when Bookclerk last read the account and
how many books came from it. Clear **Check this account for new books** to
stop Bookclerk reading that account by itself, for example for one you no
longer buy from. Its books stay in the library. Tick it again, and the next
scheduled scan reads the account.

The checks also bring back places, ratings and shelves you changed at the
store, so leave them on for an account you keep in step.

A card that says **Signed out** needs you to connect the store again.

## Your store passwords

Your store passwords are stored encrypted in the library's database. They
are never shown again, and nobody else in your household can see them.

## Download pace

Bookclerk downloads from each store account at a gentle pace, so the store
doesn't see a burst of downloads. On each store's card on **Accounts** a
line shows how many downloads started in the last day, your own included, out
of how many the account may have, and when the next automatic one can start.

- The pace only slows downloads Bookclerk starts on its own, such as
  auto-acquire. A book you choose to download starts right away.
- If the store asks Bookclerk to slow down, the account pauses for a while
  (a day for Audible, an hour for the others). **Clear pause** ends it
  early.
- **Change pace** picks the store's default, your own limits, or no limit.

## Keep your place in step with the store

Bookclerk can keep your listening place, finished books, star ratings and
reviews in step with your account on a store, so a book you started in the
store's own app carries on from the same place in Bookclerk, and the
other way round.

- On each store's card on **Accounts**, **Keep … in step with** turns it
  on or off. It is on by default for stores that support it, and the line
  names what that store keeps.
- It works only when the store account is yours alone. An account several
  people in the library share is left as it is, because the store can't
  say whose place it holds.
- Your place, finished marks and ratings go both ways. When both sides
  changed, the newer change wins. Your place is shared only between
  copies of the same recording.
- When a store won't take a change, such as clearing a rating on Audible,
  Bookclerk keeps yours.
- A review stays in Bookclerk, where the other patrons can read it unless
  you or the library turned that off. A patron who hides their own reviews
  doesn't see yours either. It goes to a store only when you tick **Also
  post on** the store when you save it, because reviews on a store are
  public. If your account is linked to another library, your review and
  that tick go there too, and that library may post it to the store account
  you connected there.
- Changes reach the store about a minute after your first change, or a
  few seconds after you close the player, and come back from the store
  after each scan and as you start a book, so it plays from where you
  stopped in the store's app.

## Disconnect a store

On **Accounts**, choose **Revoke** on the store's card. Books you already
downloaded stay where they are.

## Store by store

### Audible

Bookclerk signs in the way Amazon's own phone apps do. If downloads stop
working after a while, connect Audible again from **Accounts** to refresh
the sign-in.

Books that came with a membership, such as Audible Plus, show up in your
library alongside the ones you bought. When Audible stops letting you play
one (the book left the Plus catalog, or the membership ended), it stays in
your library and still counts toward your taste. Its page says **No
longer included**, and it has no **Acquire** button until Audible lets you
play it again. Bookclerk updates this when it scans your library.

Audible keeps your place, finished marks, star ratings and review in step
with Bookclerk (see [Keep your place in step with the store](#keep-your-place-in-step-with-the-store)),
with these limits:

- Your place goes back to Audible the way the Audible app sends it, so the
  app picks up where you stopped in Bookclerk.
- Audible has no way to take a star rating, a review or your place away.
  Clearing one in Bookclerk leaves Audible's as it is.
- Ratings are whole stars on Audible.

### Libro.fm

Books download as M4B audiobook files by default. The operator can switch
to the store's ZIP download instead.

Libro.fm keeps your place and finished marks in step with Bookclerk (see
[Keep your place in step with the store](#keep-your-place-in-step-with-the-store)).
It has no star ratings or reviews of its own, so those stay in Bookclerk.
A book you have not started on Libro.fm, or one you went back to the
start of, looks the same there, so Bookclerk sends it your place when you
have one. Libro.fm can't take a finished mark or place for a book whose
ISBN ends in X.

### Chirp

Bookclerk signs in with your Chirp email and password. It does not need
your browser.

Chirp keeps your place, finished marks, star rating and review in step with
Bookclerk (see
[Keep your place in step with the store](#keep-your-place-in-step-with-the-store)),
with these limits:

- Chirp has one star rating per book, in whole stars. Your performance
  and story ratings stay in Bookclerk.
- A Chirp review has no headline. A review you post from Bookclerk puts
  its headline on the first line of the text, with a blank line after it,
  and Bookclerk keeps your headline when it reads that review back.

  A review whose headline and text together are longer than Bookclerk can
  read back is not sent.
- Chirp ignores a place of zero. When you go back to the start, Bookclerk
  sets your Chirp place to the first millisecond instead.

### GraphicAudio

GraphicAudio sells several kinds of access. By default, Bookclerk uses the
web player access, so it does not use up one of your download attempts or
app devices. The operator can choose the ZIP download or the app's streams
instead.

GraphicAudio keeps only your place, and only for an account connected with
the app's streams, since that sign-in is what GraphicAudio keeps it for.
Its app works out finished books on your phone, and it has no ratings or
reviews, so those stay in Bookclerk.

### LibriVox

[LibriVox](https://librivox.org) volunteers read books that are in the
public domain, and everything they record is free. There is nothing to
connect, so LibriVox is not on the **Accounts** page.

1. Search in **Discover** for a book, for example *Emma*.
2. Open the result from LibriVox. Its price says **Free**.
3. Choose **Add to library**. The download starts by itself, and the book
   plays from the library once it is done.

If you see no LibriVox results, the operator has not turned LibriVox on
yet. If **Add to library** says you aren't allowed to, ask an administrator
to let you connect store accounts.

> [!NOTE]
> LibriVox makes sure a book is in the public domain in the United States.
> In other countries a book can still be under copyright, so check the law
> where you live.

### Podcasts

The library can follow podcasts. There is nothing to connect: a podcast is
added by the address of its feed. Its newest three episodes are downloaded,
then each new one as it comes out, and you can be told about new episodes.

The page to add and browse podcasts is not in the web app yet. Until it is, a
show is added through the web API; see
[Podcasts](../server/stores.md#podcasts).

## More stores

Other stores may come later, as plugins. Anyone can write a store plugin;
see [Plugins](../plugins/README.md).

For operators, every store setting and its command-line equivalent is in
the [Stores reference](../server/stores.md).
