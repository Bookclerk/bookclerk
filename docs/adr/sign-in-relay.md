# ADR: Sign-in relay

- **Status:** Accepted; the delivery modes and how a sign-in ends (points
  2 to 5, and the return URLs of point 7) are superseded by
  [Sign-ins finish where they started](sign-ins-finish-where-they-started.md)
- **Date:** 2026-12-15
- **Related:** [Browser sign-in](../plugins/abi.md#browser-sign-in),
  [Global catalog](global-catalog.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

Some providers Bookclerk links to, starting with Hardcover, sign people in
with OAuth 2.0 authorization codes and PKCE. Hardcover registers each app
once, with exact redirect URIs that must be `https` (or loopback `http`),
and gives it a public client id with no secret.

A Bookclerk library has no fixed address. It may sit on a LAN, behind a
tailnet, on a laptop, or be a branch that no browser can reach at all.
Registering every library's address with every provider is not possible,
and asking people to register their own app (or to paste a personal
token, which Hardcover's terms forbid) is not acceptable.

The library must also stay the only party that can redeem a code: it
holds the PKCE verifier and the tokens, and the tokens never leave it.

## Decision

1. **One relay Worker, registered once.** `bookclerk-link`, served at
   `link.<DOMAIN>`, is the redirect URI Bookclerk registers with each
   provider (`https://link.bookclerk.app/v1/hardcover` for Hardcover). It
   relays the provider's redirect to the library that started the
   sign-in. It holds no client secret, never sees a PKCE verifier and never
   calls the provider, so a code that passes through it is useless without
   the library.
2. **A library registers each sign-in first.** `POST /v1/sessions` carries
   the provider, the PKCE S256 challenge, the scopes (each from the
   provider's allowed list) and a delivery mode. The relay answers with a
   random session id (also the OAuth `state`), the start URL, the client id,
   the redirect URI and the issuer. The client id comes from the
   `HARDCOVER_CLIENT_ID` organization variable at deploy, so it is never
   committed and a library needs no copy of its own.
3. **Two delivery modes.**
   - **Redirect:** for a library the browser can reach. The registration
     names the library's sign-in route (`/api/portal/sign-in/<32 hex>`,
     optionally under a path prefix) on an `https` origin, or on an `http`
     origin only for private hosts (loopback, RFC 1918, link-local, CGNAT,
     ULA, `.local`, `.lan`, `.internal`, `.home.arpa`, `.localhost`). The
     relay sends the browser there with `code`, `state` and `iss`.
   - **Pickup:** for a library no browser can reach (a branch that is not
     publicly routed, the desktop window, the CLI, a clerk). The
     registration carries an ECDH P-384 public key. The relay seals the
     callback to it (HKDF-SHA256, then AES-256-GCM) and the library polls
     `GET /v1/sessions/<id>/pickup` outbound with a bearer secret it got at
     registration, at most every 2 seconds.
4. **The browser that starts is the browser that finishes.** The start
   page is a confirm screen that names the library's host (redirect mode).
   Confirming is a same-origin `POST` that sets a `__Host-` cookie bound to
   the session and only then redirects to the provider. A callback without
   that cookie is refused, so a link someone else started cannot be
   finished in a victim's browser.
5. **One use, ten minutes.** Each session is a Durable Object that deletes
   itself ten minutes after registration (an alarm), and the first valid
   callback consumes it. A pickup secret is stored only as a hash. A
   success must name the provider's issuer (`iss`, RFC 9207).
6. **Rate limits without storing addresses.** Cloudflare's rate limiter
   counts registrations, browser requests and pickups per client (an IPv4
   address, or the `/64` network of an IPv6 address), and registrations
   against a global cap. No address is stored or logged.
   Invocation logs stay off, since a callback URL carries a code.
7. **Untrusted input is parsed sans-IO.** Registration bodies, return URLs
   and callback queries go through `requests.ts`, fuzzed against
   independent oracles (see [fuzzing](../contributing/fuzzing.md#sign-in-relay-worker)).

## Consequences

- Any library can link a Hardcover account, whatever its address, and a
  branch with no inbound route works the same way.
- The relay is on the sign-in path: when it is down, new links wait, but
  libraries that are already linked refresh their tokens with the provider
  directly and keep working.
- A new provider is a new callback path and scope list in the relay,
  registered with that provider, plus its plugin.
- The relay's client id is public, as OAuth requires of a public client;
  keeping it out of git only keeps casual copies from reusing the relay.
