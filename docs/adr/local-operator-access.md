# ADR: Operator access on the same computer

- **Status:** Accepted
- **Date:** 2026-12-25
- **Related:** [Master key store](master-key-store.md),
  [First-party identity](first-party-identity.md),
  [Desktop window identity](desktop-window-identity.md),
  [One-click unsubscribe](one-click-unsubscribe.md)

## Context

Operator access crosses several borders inside one computer, and each of
them trusted something it could not check:

- One library key did every job. It sealed secrets, and the same bytes
  keyed token hashes and unsubscribe links, so a weakness in one use would
  have reached the others.
- The OpenID Connect provider signed app tokens with HS256, under a key
  made from the operator token's hash. An app's token was therefore a way to
  test guesses of a short operator token without asking the server.
- The CLI and the tray sent the operator token to whatever listened on the
  loopback port. While the daemon is stopped, any user's program can listen
  there.
- The tray opens the browser with a one-time sign-in link in its command
  line, which every user of a Linux computer can read. Another user could
  open the link first.
- The desktop window's host adds its own credential to each request on its
  scheme. It refused other pages by `Origin` and `Referer`, but a webview may
  send neither, and the window does show another site's page while someone
  joins a library.
- The page that hands out a recovery copy of the library key asked for no
  more than an operator session.

## Decision

1. **One key per purpose.** The library key is used directly for nothing new.
   Each use has its own key, derived with HKDF-SHA256 and a label that names
   the purpose (`KeyPurpose` in `bookclerk-secrets`). A new use adds a
   purpose, never reuses one.
2. **App tokens have a signing key of their own.** The provider signs with
   RS256 under a random RSA key, sealed in `encrypted_secrets` and shared by
   every node of the library. Apps check signatures with the public key at
   `/oidc/jwks`. RS256 is the algorithm every OpenID Connect client must
   support, and with it an app holds nothing that could sign. The provider
   is off while operator auth is off.
3. **An operator token has at least 32 characters.** Tokens Bookclerk makes
   are longer. One that an operator sets is refused below that.
4. **The daemon proves itself before it gets the token.** The CLI sends a
   random challenge to `POST /api/local/identity`, and the daemon answers with
   an HMAC under a purpose key of the challenge, the address it was reached
   at and its node id. The address stops a program that listens on one
   loopback address and passes the challenge on to the daemon at another. The
   node id stops one that passes it on to another node of the library, which
   has the same key and often the same address.
5. **The tray does not call the port.** It runs in the daemon's process and
   asks it directly, so it needs no token.
6. **A code the tray opens a browser with is for the daemon's user.** On
   Linux the daemon looks up the connecting socket's user in the kernel's
   connection list and refuses another user's. On macOS the tray opens the
   browser through the system, not a command line. A Windows user cannot read
   another user's command lines. A link from `bookclerk login` is given to a
   person, who may open it in any browser on the computer. Either link names
   `localhost` only while the daemon holds both `127.0.0.1` and `::1` on its
   port (or the computer has only one of them). A browser tries both, and
   another user's program may have taken the other one. Otherwise the link
   names the address the daemon does hold.
7. **The window's host knows which page it shows.** The desktop app reports
   each page load. While the page is another site's, only the app's own files
   are served, so the window can go back. A write that names no page has to
   carry a header that a page of another origin cannot add.
8. **A recovery copy asks for more than a session.** With the key wrapped by
   a password, the page asks for that password. With any other key store, it
   answers only the desktop window or a browser on the same computer, and no
   browser at all where a reverse proxy is configured, since a proxy there
   can pass for a local browser.

## Consequences

- Nothing stored changes form except what the old keys had signed or hashed.
  There is no release yet, so nothing is migrated: pending invitations and
  unsubscribe links stop working, and apps that sign in with Bookclerk sign in
  again and need RS256.
- The CLI cannot send the token through a container's port mapping or an SSH
  tunnel, because the daemon there sees another address or has another files
  directory. Run it beside the daemon, with the same files directory.
- A daemon set to listen on `127.0.0.1` alone gives links to `127.0.0.1`,
  where passkeys don't work and an identity provider needs
  `http://127.0.0.1:…` among its return addresses. Listening on both loopback addresses, the
  default, keeps `localhost`.
- The proof covers the moment before each request. A program that takes the
  port between the proof and the request would need the daemon to stop in
  that instant.
- None of this stops a program that runs as the daemon's own user, which can
  read the files directory.
