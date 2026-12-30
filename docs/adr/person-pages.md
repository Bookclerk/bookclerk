# ADR: One page per person

- **Status:** Accepted
- **Date:** 2026-12-28
- **Related:** [Work formats and shared pages](work-formats.md),
  [Series and contributor identity](entity-identity.md),
  [Patron scopes](patron-scopes.md),
  [Plugin library bindings](plugin-library-bindings.md)

## Context

A person in the library is one record (`contributors`), whatever they are
credited as. The web app still gave them two pages, one as an author and one
as a narrator, each with a follow of its own.

That split says nothing true. Many authors read their own books, and a
narrator can write one. With [several formats](work-formats.md) on every page
it gets worse: the author of a novel also writes the comic, and a podcast has
hosts. A page per role would show the same person four times, each time with a
part of their work, and a patron would have to follow each part.

## Decision

### 1. One page, and every work says what they did

A person's page is `/people/{id}` in the web app and
`GET /api/contributors/{id}` in the API, which no longer takes a `role`. Each
work on it carries the person's `roles` and its `formats`.

The web app sorts the works by these: **Books** they wrote, what they only
**read**, **Comics** and **Podcasts**. A book they wrote and read themselves
is one of their books. The [format tabs](work-formats.md) filter the page as
they do the Library.

`/authors/{id}` and `/narrators/{id}` still open the page, since links to them
are in notifications and bookmarks, and the address then changes to the new
one.

### 2. One follow

What a patron follows is a `series` or a `person`. Following someone covers
everything they write, read or host. The kinds `author` and `narrator` are
gone from the API, the plugin ABI, the messages between libraries and the
stored rows.

Listing the names of the library's books is another question, and there the
role matters: `LIBRARY.books.names` keeps `series`, `author` and `narrator`,
in a type of its own (`LibraryNameKind`).

### 3. A rule about either role hides the person

A [scope](patron-scopes.md) has separate rules for authors and narrators, and
which books a rule hides does not change. The person's page, name and follow
are hidden when a rule of either kind excludes them, in the web app and in
what a plugin looks up for the patron. One page cannot be half hidden, and
showing a page somebody asked to hide is the worse mistake.

### 4. Similar people are compared in the main role

"Similar authors" and "similar narrators" are different questions with
different answers. A page asks the one that fits: the role more of the
person's works name them in, an author when both have as many. Only the works
the reader may see are counted.

### 5. The lists stay by role

The Library's **Authors** and **Narrators** lists stay two lists, because a
patron who looks for a voice does not look among writers. Someone who does
both is in both, and both open the one page.

### 6. A podcast's host is joined like everyone else

A podcast's host is credited like an author. Whether a host is the person of
the same name is decided as for every other record
([identity](entity-identity.md)): by a shared id or by a work, co-author or
series both have, and otherwise the name joins them, unless a store lists two
people of that name.

## Consequences

- The schema and the plugin ABI are unreleased, so nothing converts old
  follows: a development library made before this change has to be reset
  ([Schema state](schema-versioning.md)).
- Every first-party plugin and all three SDKs change with the ABI.
- A patron who followed someone only as a narrator now also hears about what
  they write. There is no way to follow half a person.
- Discover still tells the two apart where it matters: a followed person who
  only reads a book counts for it as a narrator does.
