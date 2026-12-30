# The web app

You use Bookclerk in your web browser. On the computer that runs it, open
[your library](http://localhost:8787) at `http://localhost:8787`; from other
devices, use the address your operator gives you.

## Screens

**Discover**, **Library**, **Wishlist** and **Stats** are across the top of
every page, or along the bottom on a phone held upright. Everything else is
in the account menu: press your picture at the top right. It also holds **Preferences**, the light and
dark switch, **Add a branch** and **Sign out**.

- **Discover**: suggestions and catalog search across every store. See
  [Discover and wishlist](discover.md). **My taste**, at the top of
  Discover, shows the groups your suggestions are ranked by and lets you
  rename them, weight them and leave books out (see
  [My taste](discover.md#my-taste)).
- **Library**: every book in the library, whoever bought it, once
  however many accounts or formats it has. See [The Library](#the-library).
- **Wishlist**: books you wished for that are ready to play, the rest of
  your wishlist, and what everyone in the library wishes for.
- **Stats**: what you listened to, what the patrons listen to together, and
  what the library holds. See [Stats](stats.md).
- **Accounts**: connect and disconnect your store accounts. See
  [Stores](stores.md).
- **Activity**: for Administrators, Owners and the operator, what the
  library is doing now. Press the pulse icon at the top right. See
  [See what the library is doing](#see-what-the-library-is-doing).
- **Status**: for Administrators, Owners, the operator, and Members who
  own a branch, how the library does: how many branches are live, how much
  of their processor and memory running plugins have set aside, the jobs
  and messages waiting, and a card for each branch they look after. Those
  who see Activity also see there what each branch is working on.
  **Branch settings** leads to where a branch is changed.
- **Observability**: for Administrators, Owners and the operator, the
  library's own logs, traces and charts, when a store keeps them. See
  [The Observability page](../server/observability.md#the-observability-page).
- **Settings**: your account and the devices you are signed in on; and, for
  the people who run the library, patrons, what they can do, signing in,
  branches, plugins and the server. See [Settings](#settings).

Bookclerk opens on Discover. To start somewhere else, open **Preferences** in
the account menu. To switch between light and dark, use **System**, **Light**
or **Dark** in the same menu; your choice follows you to your other devices.

## The Library

### Pick a format

When the library has titles in more than one format, a row of tabs beside the
name sorts them: **All**, then **Audiobooks**, **Podcasts**, **eBooks**,
**Comics** and **Print**, for the formats it has. Dramatized recordings are
among the audiobooks. A book the library has both as an audiobook and as an
eBook is in both tabs, and once in **All**.

A tab narrows everything on the page: the shelves, the search, the count, and
the series and people you can browse. The page's address keeps it.

Small icons under each title show the formats the book comes in, the same
icons as on the tabs. A shaded icon is a format the library has; an outlined
one exists but isn't here.

### The page follows your library

The Library shows what your books have to offer, and changes as the library
does. One that holds only eBooks has no narrators, lengths or **Continue
listening**; one that holds only podcasts lists **Shows** and **Hosts**. The
first book in another format brings the format tabs, and what goes with that
format. The tabs stand beside the page's name while they fit there, and under
it when they don't. On a phone, the tabs stay at the top as you scroll through
your books. The formats make way for **Titles**, **Series** and the others
meanwhile, and come back as soon as you scroll the other way.

### Choose how it looks

Three buttons at the top right change how the Library shows its titles.
Bookclerk remembers your choice on every device you sign in on.

- **Shelves**: rows of covers to pick from, with every book under them. The
  shelves are **Continue listening**, **Recently added**, **Not started**
  and, for people allowed to download books, **Waiting to be acquired**.
  **See all** opens the whole of one. Without anything to listen to, the
  first and third are left out.
- **Covers**: every book as a cover. The slider beside the count makes the
  covers larger or smaller in this browser.
- **List**: one book a line, with its narrator, series, length, formats,
  store and status, as far as your books have them. Open a book to see its
  versions. Where the list is wide enough for columns, you can press the
  format icons for that too.

**Titles**, **Series**, **Authors** and **Narrators** browse the library, or
the format you picked, by each of those; a tile opens its
[page](discover.md#series-and-person-pages). Formats you read have no
**Narrators**, comics have **Creators** in place of **Authors**, and podcasts
have only **Shows** and **Hosts**. When the page has format tabs, these are a
second row of tabs under them.

### Find a book

Type a title, an author, a narrator or a series. Accents, punctuation and
small typing mistakes don't matter, and the start of a word is enough.

You can also type what you remember of a book, such as a character or a
place, or paste a whole description: the same box looks in the books'
descriptions. When the library has an embedding model, it also finds books
about what you ask for ("a slow mystery in a small town"), whatever words
their descriptions use.

To look in one place only, write `author:`, `narrator:`, `series:`,
`title:`, `asin:` or `isbn:` before a word. Put quotes around words that
belong together (`author:"Ursula K. Le Guin"`), and a `-` before a word to
leave its books out.

**Listening**, **Not started** and **Finished** beside the search show your
own books at that stage; in a format you read, the first is **Reading**.
**Filters** has every other way to narrow the Library: status, genre, author,
narrator, series, publisher, store, library tags, collection, your own tags,
your progress and how well books match your taste. The number beside a value
counts the whole library's books, whichever tab is open. On a phone, the
order and your progress are under **Filters** too while the page has format
tabs.

1. Press **Filters**, and open the part you want.
2. Tick as many values as you like. Two values of one part show books with
   either; values of different parts show only books with both.
3. Press **Clear all** to see everything again.

The page's address keeps your format, search, filters and order, so you can reload
or bookmark a view, or send it to someone else who uses the library.

Genres are Bookclerk's own list, so every store's books share one menu. It
lists genres, audiences (such as _Teen_), forms and themes, with each
genre's narrower ones under it, and choosing one includes the narrower ones.

In **Covers** and **List** you can sort by title, author, series, purchase
date, date added or, for audiobooks, duration, or **For you**: the books that match your taste
best first. A search or a filter shows its matches as one
list, so **Shelves** puts the shelves away until you press **Back to
shelves**.

A percentage beside a small radar says how well a book you have not started
[matches your taste](discover.md#how-well-a-book-matches).

### Open a book

Every book has a page of its own, for the books in your library and the ones
the stores sell. Open one from the Library, Discover, the wishlist or a series
page. The page has its own address, so you can keep a link to it, and your
browser's **Back** returns you to where you were.

A book that comes in several formats has one page for all of them. Buttons
under its title switch between **Audiobook**, **eBook** and the others, each
with its length and whether the library has it. The cover, details, versions
and buttons follow the format you pick. The page opens in the format of the
tab you came from. Without one, it opens in the format of the store's title
you pressed, or else in one the library has.

The top of the page has the cover, who wrote it and who reads it, and what you
can do with the book:

- **Play**, when its audio is here (see
  [Listen in the web app](listening.md)), or **Sample** for a short preview,
  which says **Loading sample…** until it starts;
- **Play next**, which puts it at the front of [Up next](listening.md#up-next);
- **Add to shelf**, for its shelf and the days you started and finished it;
- **Mark finished**;
- **Acquire**, for people allowed to download books;
- **Wishlist**, for a book the library doesn't have, or has only in
  another kind of recording than the edition you opened, such as a
  dramatised edition of a book it has as a narration.

Below that, the page has:

- its [versions](#versions-and-editions), when there is more than one;
- what it is about, its genres and its details; **What the stores say** lists
  each store's own words;
- a button for each store that sells it, which opens the store in a new tab,
  and its prices, with their history, when you came from Discover, the
  wishlist or **My taste**;
- **Included in series**, with how many of the series you have;
- [how it fits your taste](discover.md#how-a-book-fits-your-taste);
- **Your tags**, which only you see;
- its chapters;
- [ratings and reviews](#ratings-and-reviews);
- **More like this** from the library.

People who look after the library also see **Look after this book**, with the
library's own tags, converting its files and lining up its chapters.

### Versions and editions

**Versions** are the recordings or texts of a book that really differ: another
reader, a full cast, an abridged one, or another language. The library's own
come first. One whose audio is here has its own **Play**, and one that is
still to be downloaded has **Acquire**, for people allowed to download books.
Versions in other languages that the library doesn't have stay folded until
you press the button that names the languages.

**Editions** are the same version published more than once. Open them to see
each one's publisher, year and stores.

### Ratings and reviews

The big score puts every rating Bookclerk can find together: the stores', the
book sites' and those of the patrons who wrote a review here. A site with more
ratings counts for more. Choose one store, site or **Patrons** above the
reviews to see it alone.

Your own rating comes first. Give the book stars for the whole of it, its
story and its narration, and write a review if you like. Other patrons'
reviews follow, then the stores'. **Patrons** gets a score of its own once
three of them gave stars with a review.

> [!IMPORTANT]
> A review you write is shown, with your name and its stars, to the other
> patrons who can see the book, unless you or the library turned that off
> (see [Sharing reviews](../server/playback.md#sharing-reviews)). To turn it
> off, open your review and choose **Don’t share any of my reviews**, or turn
> off **Show my reviews** in **Settings → Your account**; you then no longer
> see the other patrons' either. Stars without a review stay yours
> alone, as do your shelves, dates and tags.

Tick **Also post on** the store to send the review to your store account too
(see [Keep your place in step with the store](stores.md#keep-your-place-in-step-with-the-store)).

### Bring in and download books

People allowed to download books also see **Scan stores**, which looks for
new books in every connected account, and **Acquire pending**, which
downloads every book that waits and says how many there are. **Acquire** on a
book downloads that one. Everyone else sees **Refresh**.

A library with nowhere to keep books, because no
[storage](../server/output.md#how-destinations-work) is on, shows neither
**Acquire** nor **Play**.

## See what the library is doing

Administrators, Owners and the operator have a pulse icon at the top right
of every page. A dot on it means that books are on their way or a store is
being checked for new ones; a red dot means that something needs you: a book
or a scan that failed, or a plugin delivery that stopped. It opens
**Activity**:

- At the top, how many books the library has, wait to be downloaded, are on
  their way and did not download, and where books are stored. Choose
  **did not download** to see those books in the Library.
- **Needs you**: downloads and scans that failed for good, and why. **Try
  again** asks for the same once more. A row leaves this list once the same
  thing has been asked for again, or its book is in the library after all.
- **Running** and **Waiting**: what the library is at now and what comes
  next. **Cancel** stops it.
- **Done today** and **Earlier**: what ended, well or not. The library also
  looks after itself, such as clearing out old pictures; choose **Show the
  library's own upkeep** to list that too.
- **Plugin deliveries**: what the library is telling its plugins, such as a
  new book to announce. **Retry** or **Dismiss** one that stopped, and
  **Resume** or **Cancel** one that paused.

A very long queue is cut short: the page lists the 500 newest waiting jobs,
the 200 newest open failures, the 200 newest deliveries still being made and
the 200 newest that stopped.

**Details** on any row has what a report about it needs. **Scan stores** and
**Acquire** are here as well as in the Library.

**Fill destinations** copies stored books to every place that lacks them,
such as a bucket added after the books were downloaded. It asks first,
downloads nothing, and shows what it copies under **Running**. A library with
no storage set up does not show it. See
[A place you add later](where-books-go.md#a-place-you-add-later).

## Settings

Settings is a list of pages in four groups. You see the ones you can use:

| Group | Pages | For |
| --- | --- | --- |
| You | **Your account**, **Devices and apps**, **Other libraries** | Everyone |
| Patrons | **All patrons**, **What patrons can do**, **Signing in**, **Book messages** | Administrators, Owners and the operator |
| Library | **Getting books**, **Files and names**, **Look**, **Branches** | The operator; **Look** also for Administrators and Owners; **Branches** also for Owners and people who own a branch |
| Server | **Plugins**, **Address and safety**, **Problem reports** | The operator |

- Not sure where something is? Type it in **Find a setting** at the top of
  the list, such as `passkey` or `explicit`.
- Every page, and the page of every patron and plugin, has an address you can bookmark
  or send, and the browser's Back button returns to where you were.
- On a phone, Settings opens on the list, and each page has a link back.
- A red dot beside a page means it needs you: under **All patrons** someone
  waits to be let back in, under **Plugins** one asks for something you have
  not allowed yet.
- A switch or a choice is saved as soon as you make it. A text has its own
  **Save**.
- **Book messages** shows, in totals and never by name, what the books
  the library suggested led to, and has the switches for counting it. Each
  patron decides about their own under **Your account**; see
  [Books you open from suggestions](discover.md#books-you-open-from-suggestions).
- An Owner turns on the operator's pages with **Operator access** in **Your
  account**. It ends by itself after 15 minutes, or when you choose **End
  now**.

## Roles

Everyone in a library has a role. It decides what they can do:

| Role          | Can                                                                                                               |
| ------------- | ----------------------------------------------------------------------------------------------------------------- |
| Member        | Browse the library, use Discover and the wishlist, connect their own stores, and look after the branches they own |
| Administrator | Everything a Member can, plus scan, download books and add people                                                 |
| Owner         | Everything an Administrator can, plus manage sign-in options and other Administrators                             |

An Owner or Administrator can limit which books a Member sees; see
[Limit what a patron sees](sharing.md#limit-what-a-patron-sees).

The **operator** is not a person in the library. It is the key to the
server itself: the operator token. It is used to set up the server, turn on
plugins and change server settings.

Once an Owner exists, an Owner can step up to operator powers from their
own account when needed.

## Signing in

Depending on how your library is set up, you can sign in with:

- a password, optionally with a code from an authenticator app;
- a **passkey** (your phone, computer or security key), set up in
  **Settings → Your account**;
- a button for Google, GitHub, Apple, Discord or another sign-in provider,
  if your Owner turned one on;
- your Audiobookshelf account, if your library is connected to one.

To use a passkey, choose **Use a passkey** and pick yours: you don't need to
type your username. If your browser doesn't offer the passkey, as can happen
with an older one or a security key, type your username first, then choose
**Use a passkey** again. For a password, type your username and the password.

New people join with an invite link: open it, or choose **I have an
invitation** on the sign-in page and paste it there. See
[Sharing with your household](sharing.md).

> [!TIP]
> On the computer that runs Bookclerk, the tray icon opens the library and
> can copy a one-time sign-in link for the operator.

The full reference for roles, sign-in and settings is
[Web app and sign-in reference](../server/sign-in.md).
