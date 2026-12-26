# ADR: Free titles come from open stores with no accounts

- **Status:** Accepted
- **Date:** 2026-12-25
- **Related:** [Library data model](library-data-model.md),
  [Patron scopes](patron-scopes.md),
  [Storefront feeds](storefront-feeds.md)

## Context

LibriVox publishes public domain recordings that anyone may download. It
has no accounts, so nothing a storefront plugin does today fits it: books
enter the library from the scan of a connected account, and a store that
declares `portalAuthMode = none` is a list that sells nothing.

Every book in the library is held through a store account. That is how
Bookclerk knows whose book it is, for a patron's taste, their sharing and
what stays when they leave.

Ways considered:

- **A pretend sign-in.** The plugin accepts any email. Patrons would connect
  a store that has nothing to connect, and each scan would find nothing.
- **Uploading.** The patron downloads the files and uploads them. The book
  then has no listing, chapters or readers from the store.
- **Naming LibriVox in the host.** Quick, and no other plugin could do it.

## Decision

1. A storefront may declare `catalog.openTitles`: every title its catalog
   lists is free to take with no sign-in. The host honours it only with
   `portalAuthMode = none` and `catalog.detailByProductId`, since it reads
   the title itself before it adds it. Nothing in the host names a store.
2. `POST /api/store-books/take` adds one title. The caller sends only the
   store and its product id; everything recorded comes from the store's own
   catalog answer.
3. The title is held as **free** through an account the host makes for the
   patron the first time. Its id is random, because identity ids can be used
   again after a person is removed. It has no credentials, is left out of
   scans and is not shown on Accounts. The operator, who has no identity,
   uses one account linked to nobody.
4. It takes the **Link store accounts** control and follows the patron's
   scope, because it brings books into the library just as a connected
   store does.
5. The download is a request by a person: the store's pace counts it and
   does not hold it back.

## Consequences

- Any plugin for a free catalog works the same way, with no host change.
- A store that gives away only some titles can't declare this. It would
  need a mark on each title, which can be added to the contract later.
- Accounts exist that no person connected. `library accounts` lists them,
  and revoking one takes away the patron's hold on those books.
