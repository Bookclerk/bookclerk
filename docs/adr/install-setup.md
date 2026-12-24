# ADR: An install is a clerk or a branch, and a branch runs its server

- **Status:** Accepted (decisions made with the maintainer on 2026-12-22)
- **Date:** 2026-12-22
- **Related:** [Desktop window identity](desktop-window-identity.md),
  [Libraries and branches](../server/branches.md)

## Context

Bookclerk ships as a server (`bookclerkd`) and as a desktop app. The desktop
app first opened no port at all: its window reaches the host in-process, and
nothing else on the computer could. That kept it simple, but a branch that
only its own window can reach is half a branch. A browser, a player app and
the `bookclerk` command can't use it, invite links name an address nobody
answers, and a store's sign-in page, which belongs in the person's own
browser, has nowhere to load from.

A computer that is only a client of someone else's library has none of those
needs. It holds nothing to serve.

## Decision

1. **An install is one of three kinds**, read from what it holds and never
   from a stored flag (`InstallKind`):

   | Kind   | What it holds                                                                 |
   | ------ | ----------------------------------------------------------------------------- |
   | Fresh  | No Owner or Administrator, no joined library, no library card                 |
   | Clerk  | A library card, and nothing of its own                                        |
   | Branch | A library of its own (an Owner or Administrator), or a join to another library |

2. **A branch runs its server; the others open no port.** The desktop app
   serves `daemon.listen` while it is a branch, from launch or from the
   moment it becomes one, without a restart or a setting. The address is the
   same as `bookclerkd`'s and defaults to loopback, so nothing beyond the
   computer reaches it until the operator changes that. The window still uses
   its own scheme, never the port, and works when the port doesn't.
3. **First run asks.** With a screen, a new install chooses to be a clerk or
   a branch. Without one it can only be a branch, since a clerk is a window
   on another library.
4. **A branch outlives its window.** Closing the window leaves the branch
   running in the tray, and it starts again when the person signs in to the
   computer. Closing a clerk's window ends the app.
5. **Packages have installers on every platform**, open the desktop app where
   there is a screen, and carry the `bookclerk` command either way.

## Consequences

- One desktop process now answers two kinds of caller. What only the window
  may do is decided per request (`embedded::as_window`), not for the process:
  a browser on the port gets no operator token, no kept session and no
  window player, and signs in as it would on `bookclerkd`.
- Every program on the computer can reach a desktop branch's port, as it can
  `bookclerkd`'s. Operator auth protects both, and an address beyond loopback
  with auth off is refused on both.
- `bookclerkd` and the desktop app want the same default port. The desktop
  app keeps trying while other programs hold every address, and its window
  works meanwhile. Whatever is still connected when a server stops is cut off
  after a few seconds, since the process lives on.
- The desktop app's tray opens its window, not a browser, and is there only
  for a branch. Where the desktop shows no tray icons, closing the window asks
  first, so a branch never keeps running unseen without the person's say.
- Starting with the computer is on for a new branch and then the person's to
  change. The app never turns it back on.
- On Linux the two kinds of computer get two packages: the desktop app's, and
  `bookclerk-server` for one without a screen, which needs no webview and
  starts its service on install. They exclude each other.
- A public address through an ingress plugin stays `bookclerkd`'s.
