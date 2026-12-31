# Sign-in relay

The `bookclerk-link` Worker is the one OAuth redirect URI Bookclerk
registers with providers such as Hardcover. It relays a provider's
callback to the self-hosted library that started the sign-in: it seals the
code to that library's key and shows the browser a short finish code, which
the person types into their own library to let it fetch the sealed code. It
holds no client secret, never sees a PKCE verifier and never calls the
provider. The design is in the
[sign-in relay ADR](../../docs/adr/sign-in-relay.md) and
[Sign-ins finish where they started](../../docs/adr/sign-ins-finish-where-they-started.md).

## What is here

| File                    | What it does                                                                     |
| ----------------------- | -------------------------------------------------------------------------------- |
| `worker.ts`             | The routes, security headers, rate limits and browser cookie                      |
| `client-network.ts`     | The network the rate limits count: an IPv4 address, or an IPv6 address's `/64`   |
| `arrivals.ts`           | Which page views count toward the [daily totals by country and language](../../docs/server/diagnostics.md#visits-by-country-and-language) |
| `requests.ts`           | Sans-IO parsers for registrations, callbacks, finish codes and pickup secrets    |
| `session.ts`            | The `LinkSession` Durable Object: one sign-in, ended by its finish code, five wrong ones or ten minutes |
| `seal.ts`               | ECDH P-384, HKDF-SHA256 and AES-256-GCM sealing of a callback for pickup         |
| `pages.ts`              | The confirm, finish code and error pages: branded, no scripts, one hashed style sheet |
| `brands.ts`             | The Bookclerk mark and each target's logo, as data URLs                          |
| `requests.fuzz.test.ts` | Seed replay and seeded mutation fuzzing against independent oracles              |
| `corpus/`               | Seed corpora for registrations, callbacks and finish codes                       |

## Routes

| Route                                | Who calls it | What it does                                                        |
| ------------------------------------ | ------------ | ------------------------------------------------------------------- |
| `POST /v1/sessions`                  | A library    | Registers a sign-in and returns its start URL and the client id     |
| `GET /v1/start/<id>`                 | A browser    | The confirm screen                                                  |
| `POST /v1/start/<id>`                | A browser    | Binds the browser with a cookie and redirects to the provider       |
| `GET /v1/hardcover`                  | A browser    | Hardcover's callback: seals the code and shows the finish code |
| `POST /v1/sessions/<id>/pickup`      | A library    | Trades the finish code for the sealed callback (`200`); `409` before there is one, `422` for a wrong code |
| `GET /robots.txt`                    | Crawlers     | Disallows everything                                                |

The confirm screen counts toward daily totals of visits by country and by
browser language, which the diagnostics Worker keeps (the `VISITS` binding).
Nothing about the sign-in, its provider or its library is sent, and the
callback isn't counted. `arrivals.ts` is the same file as in `tools/site`
and `tools/diagnostics-collector`; change all three together.

## Pages

The pages carry Bookclerk's colors and mark beside the target's logo
(Hardcover's today), in light and dark. Their one style sheet is inline
and allowed by its SHA-256 in the CSP (`style-src`), images are data URLs
(`img-src data:`), and nothing runs or loads from elsewhere. Changing
`STYLE` means updating `STYLE_HASH`; a test fails when they differ. A new
target adds its logo to `brands.ts`, its key to `TARGETS` and its button
color under its class in `STYLE`.

## Develop

```sh
npm ci
npm run typecheck
npm run lint
npm test            # Vitest in the Workers runtime, fuzzing included
npm run coverage    # the same, with V8 coverage under coverage/
```

## Deploy

[`link-deploy.yml`](../../.github/workflows/link-deploy.yml) deploys on a
push to `main` that changes `tools/link/`, and on demand. It needs:

1. The repository secrets `CLOUDFLARE_API_TOKEN` and
   `CLOUDFLARE_ACCOUNT_ID`, shared with the other Worker deploys (see
   [Cloudflare Worker deploys](../../docs/contributing/automation.md#cloudflare-worker-deploys)).
   The token must be allowed to deploy `bookclerk-link` and add its custom
   domain.
2. The organization variable `DOMAIN`. The Worker is served at
   `link.<DOMAIN>` as a custom domain, which the deploy adds.
3. The organization variable `HARDCOVER_CLIENT_ID`, the client id of the
   app registered with Hardcover with the redirect URI
   `https://link.<DOMAIN>/v1/hardcover`. It is public, not a secret, and is
   passed to the Worker at deploy, never committed.

Without any of them the deploy posts a notice and deploys nothing. The
Durable Object needs no setup: its migration runs on the first deploy.
