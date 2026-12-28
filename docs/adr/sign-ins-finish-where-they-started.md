# ADR: Sign-ins finish where they started

- **Status:** Accepted
- **Date:** 2026-12-25
- **Related:** [Sign-in relay](sign-in-relay.md),
  [Store sign-in from apps](store-sign-in-from-apps.md),
  [Browser sign-in](../plugins/abi.md#browser-sign-in)

## Context

A browser sign-in links a provider's account (Hardcover, Audible) to the
person who started it on their library. The person who starts it and the
person who signs in must be the same, and nothing checked that fully:

- **The relay.** Anyone can run a library and register a sign-in with the
  relay. They could send its start link to somebody else, who pressed
  Continue, approved at Hardcover, and so linked their Hardcover account to
  a stranger's library. The browser cookie the relay set tied the callback
  to the browser that pressed Continue, not to the person at the library.
- **The library's own sign-in pages.** `/api/portal/sign-in/<token>`
  answered any browser that had the address. A person on a library could
  send theirs to somebody else, who then signed in to Amazon on a page of a
  library they trust, and their Audible account went to the sender.

A sign-in page can't rely on the library's session cookie alone. A
clerk's person has no session in the system browser, and a form posted from
the sandbox those pages run in comes from an opaque origin, so browsers send
no `SameSite=Lax` cookie with it. `SameSite=None` needs `https`, which a
library on a home network often has not.

We considered naming the library on the relay's page and leaving it to the
person to notice a wrong one. A stranger chooses that name, so it proves
nothing.

## Decision

1. **Every relay sign-in ends with a finish code.** After the provider's
   approval the relay shows the browser an eight-letter code. The person
   types it into the page their own library serves, and the library presents
   it, with its pickup secret, to fetch the sealed callback. The relay never
   sends a browser back to a library and never says on its own that a
   sign-in went through.
2. **The code is short because guessing is bounded.** It has eight letters
   of a 20-letter alphabet (no vowels, no look-alikes), is kept only as a
   hash, and works for one sign-in. Five wrong codes end the sign-in, and it
   ends anyway ten minutes after it was registered.
3. **One delivery mode.** Every library fetches the callback itself, sealed
   to a key it made for this sign-in. The redirect mode and its return URLs
   are gone.
4. **The library shows a sign-in's pages to one person.** The first page
   opens for the session of the person who started it, and sets a cookie for
   that sign-in's path (`HttpOnly`, `SameSite=Lax`, `Secure` on an `https`
   library). Every later page needs the cookie or that session; another
   browser gets a `403` and the store hears nothing.
5. **A sandboxed form's answer is fetched with a second request.** A form
   posted with `Origin: null` and no cookie still reaches the store. A
   redirect or the end of the sign-in is answered at once. A page is kept
   and the browser is sent (`303`) to the same address, which it asks for
   with the cookie. A form posted from another site is refused, so a
   provider that returns to the library must do so with a redirect.
6. **A page's parts are served without the cookie.** Images, scripts and
   script requests from the sandbox carry none. They go by the browser's own
   `Sec-Fetch-Mode` and `Sec-Fetch-Dest`, or by `Accept` where a browser
   sends neither (plain `http` on a network address). None of them can be
   shown as a page.
7. **The first page says whose account it connects.** Every sign-in starts
   at the library's own page, which names the plugin
   ([Store sign-in from apps](store-sign-in-from-apps.md), point 7). It also
   names the person whose account the sign-in connects, and says to close the
   tab if that is somebody else. Opening the one-use address of a clerk or the
   desktop app gives that browser the cookie; without it, or the session of
   the person who started it, the page is refused too.

## Consequences

- Linking Hardcover takes one more step, and works the same on every
  library, with or without an address a browser can reach. It needs the web
  app: the CLI has no page to type the code into.
- A stranger who sends out a relay link gets nothing unless the other person
  also tells them the code. The page with the code says never to give it to
  anyone.
- Somebody who opens another person's sign-in address sees a page that says
  so, and no store page.
- Somebody sent a clerk's one-use address within its two minutes sees whose
  account it connects, and can still press Continue. Both cases need the
  person to go on past a warning.
- A browser that refuses cookies cannot finish a store sign-in, as it cannot
  sign in to the library.
