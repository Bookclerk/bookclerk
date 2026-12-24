# Wikipedia provider

A `metadata` plugin (id `wikipedia`) that answers two calls. `passages`
returns the plot section of a book's Wikipedia article, as plain text:
Discover embeds it into the work's narrative vector, so books that read
alike sit near each other even when their store descriptions are thin.
`person` returns the biography and picture of an author or narrator for
their page. It runs in `workerd` and reaches only `www.wikidata.org`,
`query.wikidata.org`, `*.wikipedia.org` and `commons.wikimedia.org`.

## Plot summaries

- The work is found by its identifiers, never by its title: one Wikidata
  search for items whose Open Library id (P648) is one of the work's Open
  Library work or edition ids, or, when that finds nothing, one Wikidata
  Query Service query for items whose ISBN-13 (P212) or ISBN-10 (P957) is
  one of up to three of its ISBNs, in every hyphenation Wikidata may store
  (the API's search caps a query at 300 characters, too short for them).
- An item that is an edition leads to the work it is an edition of
  (P629); the work's Wikipedia sitelinks in the library's languages (up to
  three) name the articles.
- Each article's plot section (`Plot`, `Synopsis`, `Handlung`, `Résumé` and
  their equivalents in about fifteen languages) is read with its
  subsections, headings dropped and cut at a paragraph end at 64 KiB. A
  section under 200 characters is left out.
- Each passage carries the revision id, a permanent link to that revision
  and the licence (`CC-BY-SA-4.0`). The host keeps the text with the
  link, revision and licence, and embeds it.

## Biographies and pictures

- One Wikidata Query Service query looks for the person every way the
  request allows, and the most certain way that finds anyone decides: their
  Amazon author id (P4862, the same as Audible's author ASIN) or Open
  Library author id (P648); then the author (P50) or narrator (P2438) with
  this name of a work with one of the asked ids; then, for narrators only,
  the exact name.
- A name alone counts only when it leaves one person: the only human of that
  name who is an audiobook narrator, else a narrator, else a voice actor, or
  an actor who is the only human of that name. Two candidates are nobody.
- The biography is the introduction of the person's article in the library's
  most preferred language that has one, with its permanent link, revision
  and licence.
- The picture is the item's image (P18): a 960 pixel wide copy from
  Wikimedia Commons, with who made it and its licence for the credit line.

## Requests

- Requests go one after another, half a second apart, with `maxlag=5` as
  Wikimedia's API etiquette asks. HTTP 429 and 503 and the `maxlag` and
  `ratelimited` errors are reported as rate limited, with the
  `Retry-After` wait (five seconds when none is sent).
- `lookup`, `search`, `chapters` and `editions` are not served.
- `health` answers without a request.

Wikimedia asks API clients to name themselves and a contact. Set the
`contact_email` setting and it goes in the `User-Agent`.

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/metadata-wikipedia
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
