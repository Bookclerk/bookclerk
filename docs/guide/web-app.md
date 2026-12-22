# The web app

You use Bookclerk in your web browser. On the computer that runs it, open
<http://localhost:8787>; from other devices, use the address your operator
gives you.

## Screens

**Discover**, **Library** and **Wishlist** are across the top of every page,
or along the bottom on a phone. Everything else is in the account menu: press
your picture at the top right. It also holds **Preferences**, the light and
dark switch, **Add a branch** and **Sign out**.

- **Discover**: suggestions and catalog search across every store. See
  [Discover and wishlist](discover.md). **My taste**, at the top of
  Discover, shows the groups your suggestions are ranked by and lets you
  rename them, weight them and leave books out (see
  [My taste](discover.md#my-taste)).
- **Library**: every book in the library, whoever bought it, once
  however many accounts or formats it has. Search by title, or by
  `author:`, `narrator:`, `series:`, `asin:` or `isbn:`. When the library
  has an embedding model, switch the search from **Words** to **Meaning**
  and describe what you are after ("a slow mystery in a small town"); it
  finds books about that, whatever words their descriptions use. Open a
  book to see **More like this** from the library and
  [how it fits your taste](discover.md#how-a-book-fits-your-taste). Filter by acquire
  status, format, or one author, series, genre, narrator, publisher,
  store, your own tags or your progress, and sort by title, author,
  series, purchase date, date added or duration. Genres are Bookclerk's
own list, so every store's books share one menu: the **Genre** filter
lists genres, audiences (such as *Teen*), forms and themes, with each
genre's narrower ones under it, and choosing one includes the narrower
ones. A book's page shows its genres; **What the stores say** under them
lists each store's own words. Open a book to mark it
  finished, rate it (overall, story and narration), write a review and give it your own
  tags under **Your copy**; these are yours alone, even when you share a
  store account. Tick **Also post on** the store to send the review to
  your store account too (see
  [Keep your place in step with the store](stores.md#keep-your-place-in-step-with-the-store)). Press **Play** on a book to listen to it; books you are
  part way through are on the **Continue listening** shelf at the top. See
  [Listen in the web app](listening.md). Switch from **Titles** to
  **Series**, **Authors** or **Narrators** to browse the library by them;
  each tile opens its
  [page](discover.md#series-author-and-narrator-pages). People allowed to download books
  also see **Scan** and **Acquire pending** here.
- **Wishlist**: your wishlist and the Global queue everyone shares.
- **Accounts**: connect and disconnect your store accounts. See
  [Stores](stores.md).
- **Status**: for Administrators, Owners, the operator, and Members who
  own a branch, the health of the server and of the branches they look
  after.
- **Settings**: your profile, password, passkeys and sessions; and, for
  the people who run the library, users, sign-in options, plugins and
  server settings.

Bookclerk opens on Discover. To start somewhere else, open **Preferences** in
the account menu. To switch between light and dark, use **System**, **Light**
or **Dark** in the same menu; your choice follows you to your other devices.

## Roles

Everyone in a library has a role. It decides what they can do:

| Role | Can |
| --- | --- |
| Member | Browse the library, use Discover and the wishlist, connect their own stores, and look after the branches they own |
| Administrator | Everything a Member can, plus scan, download books and add people |
| Owner | Everything an Administrator can, plus manage sign-in options and other Administrators |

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
  **Settings → Account**;
- a button for Google, GitHub, Apple, Discord or another sign-in provider,
  if your Owner turned one on;
- your Audiobookshelf account, if your library is connected to one.

New people join with an invite link; see
[Sharing with your household](sharing.md).

> [!TIP]
> On the computer that runs Bookclerk, the tray icon opens the library and
> can copy a one-time sign-in link for the operator.

The full reference for roles, sign-in and settings is
[Web app and sign-in reference](../server/sign-in.md).
