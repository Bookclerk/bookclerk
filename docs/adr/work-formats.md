# ADR: Work formats and shared pages

- **Status:** Accepted
- **Date:** 2026-12-28
- **Related:** [Library data model](library-data-model.md),
  [Series and contributor identity](entity-identity.md),
  [Player API](player-api.md)

## Context

The library holds audiobooks, and can hold ebooks and print books. Podcasts
and comics come next. The [data model](library-data-model.md) already says
what each title is, in three places: the work's kind (`book`, `podcast`), the
expression's kind (`narration`, `text`, `graphic` and so on) and the edition's
carrier (`audio`, `ebook`, `print`).

None of the three is what a patron looks for. A comic is an `ebook` with a
`graphic` expression, and a podcast episode is `audio`, as an audiobook is.
The Library offered two of them as separate filters, **Format** and **Type**,
and a row said "7 editions" without ever saying which.

A separate section per format would be simple to build. It would also show one
book three times, as an audiobook, an ebook and a print book, with the shared
facts (author, series, ratings, what the patron thinks of it) split among
three pages.

## Decision

### 1. A format is derived, never stored on a title

A format is one of `audiobook`, `podcast`, `ebook`, `comic` and `print`.
`WorkFormat::of` in `bookclerk-resolve` works it out from the three kinds, so
no plugin declares it and no record can disagree with it. A dramatized
recording is an audiobook: it is a version, not a format.

The library index keeps two lists per work, computed at refresh:

- **`formats`**: the formats the work has an edition in;
- **`held_formats`**: those with an edition someone holds, or that was
  acquired.

### 2. Formats replace the carrier and work kind on the page API

`GET /api/library/works` takes `format`, which matches `held_formats`, and so
do the lists of series, authors and narrators. The `media_kind` and `kind`
filters and facets are gone, and so is `media_kinds` on a row. The API is not
yet stable, so there are no aliases. An edition keeps its `media_kind`, which
is a fact about the file.

### 3. One card and one page per work

A work has one card and one page, whatever formats it comes in. Tabs only
filter: a work the library has in two formats is in both tabs and once in
**All**. A tab is shown for a format the library holds a title in, and there
are no tabs while there is only one. The tab is part of the page's address.

A card marks the formats of its work with the tabs' own icons, shaded for a
held one and outlined for one that exists but is not held. The marks show only
where they say what the tab doesn't: on a work in several formats and, in
**All**, on one that isn't listened to. A library of one format looks as it
did before formats.

### 4. A book page has versions, and versions have editions

The page shows one format at a time. Within it:

- **Versions** differ in what a patron hears or reads: the narrators, a full
  cast, an abridgement or the language. They are grouped from what the stores
  say, so two expressions with the same narrators, language and abridgement
  are one version on the page even where the catalog has not joined them.
- **Editions** of one version differ only in who published them, when, and
  where they are sold.

A number of editions is only ever shown where it opens the list of them.

What a store says about its own edition (length, narrators, publisher, price)
is shown only while the page is in that edition's format.

### 5. An adaptation is a work of its own

A graphic novel of a novel has other creators and another text. It is a
separate work, to be linked with the novel by a relation the data model does
not have yet. Joining the two would put a comic's artist on the novel.

## Consequences

- The columns of the library index change (`library_work_rows` keeps
  `formats` and `held_formats` in place of `media_kinds`). The schema is
  still unreleased, so a development library made before this change has to
  be reset ([Schema state](schema-versioning.md)).
- Links and bookmarks that used the `media_kind` or `kind` filters show the
  library without them.
- Discover and the store search carry only audiobooks today, so they have no
  tabs. They gain them with the first storefront that sells another format.
- A card shows one cover for all formats, a wish names a book rather than a
  format of it, and a patron's place is kept per edition as before.
- Filter counts are for the whole library, not for the tab.
- A page grouped from what stores say can part two recordings that are the
  same one, when a store spells a narrator differently. The catalog's own
  records are untouched, so better data fixes the page.
