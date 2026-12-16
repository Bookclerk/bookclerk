# Hardcover metadata provider

A `metadata` plugin (id `hardcover`) that answers book lookups, title
searches and edition placement from [Hardcover](https://hardcover.app). It
runs in `workerd` and reaches only `api.hardcover.app` and the Bookclerk
sign-in relay, `link.bookclerk.app`.

Hardcover's API runs every request as a Hardcover account, so the plugin
also has a `storefront` entrypoint that links one. An administrator links
an account from Accounts, which signs in through the relay with OAuth and
PKCE (see the [sign-in relay ADR](../../../../docs/adr/sign-in-relay.md)),
then picks it in the plugin's **Lookup account** setting. The host hands
that account's sign-in to each metadata call, refreshes it ahead of
expiry, and stores Hardcover's rotated refresh token. Linking asks for
`read:catalog`, `read:me` and `offline_access` only. Without a lookup
account the plugin stays up and every call fails as unauthorized.

Hardcover allows 5,000 query units a day per account. The manifest's
`[metadata]` table spends at most 40% of them on lookups (2 units for a
lookup, 1 for a search or an edition placement), so the rest stays free
for the person's own use; the host refuses calls past the share as rate
limited until the next UTC midnight.

- `lookup` takes ISBNs and ASINs (Open Library ids are ignored) and makes
  one GraphQL request for the editions they name, each with its book. The
  record describes the edition: its ISBN-13 and ASIN, title, cover,
  publisher, language, release date, carrier, audio length and narrators.
  The description, genres (Hardcover's `Genre` tags), series, rating and
  authors come from the book. Each credit carries the Hardcover author id
  (`storeContributorId`) and each series its Hardcover series id.
- `search` takes a title and, optionally, an author, runs Hardcover's book
  search, and keeps only hits whose title overlaps the one asked for. A
  hit is a book (a work), so its record carries no edition identifiers.
- `editions` places up to 50 ISBNs and ASINs with one request: each placed
  identifier's group lists its book's editions in the wanted carriers and
  the ISBNs of the book's editions whose carrier Hardcover does not record.
  Groups name no work identifier, because Bookclerk has no identifier
  scheme for Hardcover's book ids yet.
- `chapters` is not served.
- `health` answers without a request.

An edition's carrier comes from Hardcover's reading format, or, when that
is unset, from its written format ("Audible Audio", "Kindle Edition",
"Paperback"). An edition with neither is left out, since the host drops
records whose carrier is unspecified.

Hardcover rate-limits each token and counts the fields a query selects, so
each call makes one request and selects only what the record needs. A
`429` answer is reported as rate limited with its `Retry-After`. The API
terms forbid using its data to train large language models.

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/metadata-hardcover
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
