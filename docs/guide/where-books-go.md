# Where your books go

When Bookclerk downloads a book, it saves a finished audiobook file, with
its cover and chapters, to one or more places you choose. These places are
called **destinations**.

## A folder on this computer

Out of the box, books go to the `Audiobooks` folder inside Bookclerk's
files folder. That is `BookclerkFiles` when you started with `cargo dev`.

To use another folder, such as the one your Audiobookshelf or Plex server
reads, the operator opens **Local output** in **Settings → Plugins** and changes
**Output root**.

## Cloud storage

Bookclerk can also save to Amazon S3, or to a storage server that works the
same way, such as MinIO.

1. Start Bookclerk with the optional plugins (`cargo dev --optional`),
   which include **s3**.
2. The operator turns **s3** on in **Settings → Plugins**.
3. The operator opens it there and fills in the bucket name and keys.

You can use a folder and cloud storage at the same time. Each new book goes
to every destination that is turned on, unless the operator gives a
destination a filter: for example, podcasts only in one place, or one
person's books in their own folder (see
[Choosing which books a destination takes](../server/output.md#choosing-which-books-a-destination-takes)).

The library can also keep each book in more than one format, such as an
M4B for the shelf and a small MP3 for an old player, and send each copy
to the places that want it (see
[Keeping several copies](../server/output.md#keeping-several-copies)).

### A place you add later

A destination you turn on later starts without the books you already have.
To copy them there:

1. Open **Activity** and choose **Fill destinations**. An Administrator, an
   Owner or the operator can do this; an Administrator limited to their own
   store accounts copies only those accounts' books. The operator also finds it as **Copy
   them** on the destination's page in **Settings → Plugins**.
2. Say yes to the question. Bookclerk copies each book from a place that has
   it, downloads nothing from a store, and overwrites nothing.
3. Follow it under **Running** in **Activity**. **Cancel** stops it, and the
   books already copied stay.

For a large library this takes hours and uses your upload and storage. If
the new place should hold only some books, give it a filter first.

## How files are named

**Settings → Files and names** sets how folders and files are named. Pick a
**naming profile**:

- **audiobookshelf**, the default, puts each book in an author and series
  folder that Audiobookshelf understands.
- **classic** matches Libation's defaults.
- Or turn to **Name it myself** and write your own folder and file
  templates.

The top of the page shows an example: where a sample book would be saved with
these settings. A destination that has naming settings of its own can differ.

The same page also sets:

- the file format: one M4B file per book by default, or MP3;
- whether to save the cover image, a companion PDF and chapter information
  beside each book.

Every book's path carries a short call number, such as `[1a2b3c4d]`. With
the audiobookshelf profile it ends the file name, for example
`Author/Series/1 - Title/Title [1a2b3c4d].m4b`. With the classic profile it
ends the folder name instead, for example
`Title [B0XXXXXXXX] [1a2b3c4d]/Title [B0XXXXXXXX].m4b`.

The id comes from the store's product, so the same book gets the same id
every time it is scanned. It keeps two different editions of a book, such as an
abridged and an unabridged recording, from ever overwriting each other.

If you write your own templates, they must include it too. If you own a
book on two accounts, it is downloaded once and both copies point at the
same files.

## Books you already have

If you already keep audiobooks in a folder or bucket, Bookclerk can match
them to your library instead of downloading them again. Ask your operator
to run a scan with storage matching (see the
[Output and destinations reference](../server/output.md)).

For operators, every destination setting, naming template and command-line
equivalent is in the [Output and destinations reference](../server/output.md).
