# ADR: Hosted dashboard

- **Status:** Accepted (2026-12-27). Not implemented.
- **Date:** 2026-12-26
- **Related:** [Ingress plugins](ingress-plugins.md),
  [Direct connections](direct-connections.md),
  [Player API](player-api.md),
  [State that follows the person](person-state.md),
  [Sign-in relay](sign-in-relay.md),
  [Install setup](install-setup.md),
  [Library catalog network](library-catalog-network.md)

## Context

Ingress plugins give an install a public address, but every provider asks
for something: a Cloudflare account and an API token, an ngrok account, or
a domain name. Setup runs on the command line, and the desktop app cannot
serve a public address at all. People who want to reach their library from
a phone, and do not run servers, are left out.

A hosted service can remove those steps. The library, its files and its
keys must stay on the person's own computer, and the service should hold
as little as possible about it.

## Decision

### 1. A dashboard, a relay and a clerk

| Part | Address | Holds |
| --- | --- | --- |
| **Account site**, `bookclerk-account` | `my.<DOMAIN>` | Accounts, subscriptions, and the setup of each library's address |
| **Hosted relay**, `bookclerk-relay` | One host name for each library, on a domain of its own | Each library's connection, and nothing after it closes |
| **Hosted clerk**, `bookclerk-hosted-clerk` | None of its own; the relay calls it | A copy of the book list and progress of each person who agreed |

They are separate Workers, so the one that stores reading data is not the
one that handles billing or carries traffic. The relay learns from the
account site whether a library is active, and never handles account or
payment details. All three run in a Cloudflare account of their own, so a
limit or a suspension there does not reach the website, the sign-in relay
or the catalog.

The library's host name is its landing page. A visitor gets the install's
own web app while the library is connected, and the hosted clerk while it
is not.

One wildcard DNS record and one Worker route cover every library, so a new
library needs no DNS change. The relay answers only for names the account
site has marked active. Section 3 covers the form of a name and its
certificate.

### 2. The install serves the web app

The relay passes requests to the install, which serves its own web app at
its own host name while it is connected. The web app always matches the install's version, and
passwords, passkeys, single sign-on and permissions work as they do today.

The account site never shows a library's contents. It links to the
library's address.

### 3. Libraries live on a separate domain

Library host names are never under `<DOMAIN>`. Each install serves its own
pages, so a browser that blocks one harmful install must not block the
project's site, and a library must not share cookies or passkey scope with
the account site.

Libraries on one domain can still set cookies for each other's parent. The
host therefore names its session cookies with the `__Host-` prefix on
every `https` address, which a browser accepts only from the exact host.
The domain is offered to the Public Suffix List once it qualifies, as
`*.<LIBRARY_DOMAIN>`, so that browsers also keep apart two libraries with
the same number.

A library's address is a name and a number, such as
`smith.2.<LIBRARY_DOMAIN>`:

- **The Owner picks the name; the account site gives the number.** It is
  the lowest number that name has never had, starting at 1. Names can
  therefore repeat and stay easy to remember, and every library has a
  number, the first one included.
- **A name and number are given out once.** When a library leaves, its
  number stays taken for that name.
- **A name is one DNS label** of lowercase letters, digits and hyphens. It
  may not be only digits, or start with `xn--`, which could be made to look
  like another name. The account site keeps a list of names it refuses.
- **The number has a certificate before it is used.** A wildcard
  certificate covers one level, so each number needs its own entry
  (`*.2.<LIBRARY_DOMAIN>`), which every library with that number shares.
  [One certificate holds up to 50 entries](https://developers.cloudflare.com/ssl/edge-certificates/advanced-certificate-manager/),
  so numbers are prepared in blocks ahead of need. The account site gives
  out a number only when its certificate is active. The entries are
  wildcards, so public certificate logs show no library's name. How many
  certificates the domain may hold is checked before the service opens, and
  the account site refuses a name that has run out of numbers.

### 4. Two sign-ins

The Bookclerk account covers the subscription and the list of libraries.
It gives no access to a library: the library's own sign-in does that, and
only its Owner decides who has one. People who use a library need no
Bookclerk account.

### 5. A new ingress plugin, sharing the relay's code

`bookclerk_relay` is an ingress plugin of the relay kind. It speaks the
protocol the Cloudflare relay plugin speaks, from one shared source, so
both relays get each fix. It adds one optional method to the ingress
entrypoint: short-lived TURN credentials for
[direct connections](direct-connections.md#5-turn-is-the-audio-fallback).
The method ships in `plugin.capnp` and every SDK together.

The relay protocol changes in one way. Today a socket is busy until its answer
has been sent, so six sockets serve six requests. A socket only carries
short notices, so one socket will announce many requests at once. The
relay caps requests for each library and keeps part of the cap for
requests that are not audio, so streams cannot crowd out pages.

### 6. Linking a library

1. The install makes a 32-byte secret, registers its SHA-256 with the
   relay and gets a random library id.
2. The install shows a short code, good for one use and ten minutes.
3. The Owner types the code at the account site and picks a name, and the
   site adds the number.
4. The install signs in with its id and secret when it dials out.

The id, the secret check and their parsers are the ones the Discord bot's
Worker uses, moved to a shared folder. The connections stay apart: a chat
bot asks narrow questions, and a dashboard carries whole sessions.

Turning the address on changes the library's public origin, so passkeys
made for an earlier address stop working there. The host refuses the
change until an Owner has another way to sign in, and says what will stop.

### 7. Which path carries what

| Traffic | Path at a hosted address | Can the service read it as it passes? |
| --- | --- | --- |
| First page load and sign-in | The relay | Yes |
| The web app's requests once connected | WebRTC, direct or through TURN | No |
| The web app's requests when WebRTC fails | The relay | Yes |
| The web app's audio | WebRTC, direct or through TURN; never the relay | No |
| Player apps, audio included | The relay | Yes |

"No" means that the service cannot read that traffic. It still sees the
session cookie at sign-in, so a hostile relay could act as the person and
ask the library for the same things itself
([what the relay can still see](direct-connections.md#9-what-the-relay-can-still-see)).

[Direct connections](direct-connections.md) are on by default at a hosted
address. The host refuses the web app's audio routes there, so no fault in
the web app can send audio through the relay unnoticed. The relay works
without direct connections, but the web app plays no audio through it, so
both ship before anyone is invited.

### 8. Player apps use the relay, on by default

Player apps speak plain HTTPS and Socket.IO, so they cannot use WebRTC.
They reach `/player` through the relay, with no open port at home. This is
on by default, because people expect an app to work at the library's
address, and an Owner can turn it off.

The host narrows what passes this way:

- Only `/player` routes are for apps, and cards made there work nowhere
  else ([Player API](player-api.md)).
- Apps sign in with a player password. The browser sign-in for apps is
  refused at a hosted address, because it would show the relay the
  library's own sign-in for the sake of an app.
- The page that makes a player password says that the service can read what
  the app sends and plays.

Nobody is exposed by the default alone: an app can sign in only after a
person makes a player password for it.

### 9. The hosted clerk answers while the library is away

The hosted clerk shows a person's book list, covers, progress and wishes
from its copy, with a notice that the library is offline and the time of
the last update. It holds no audio and never asks for any, so it cannot
play a book. It cannot scan, acquire, or manage people, plugins or
settings.

- **Consent.** It is offered to each person, and off until that person
  agrees. The question says that the service stores the copy and can read
  it. Withdrawing deletes the copy. An Owner can turn the clerk off for the
  library, which deletes every copy.
- **Access.** The person approves it on the library, as they approve any
  clerk. Its scope is new and narrower than a library card: the person's
  book list and covers, and their own state. It grants no copies and no
  audio, and the library can revoke it.
- **Filling the copy.** The clerk reads through the relay while the
  library is connected. Its token is sealed with a key held as a Worker
  secret, apart from the copies.
- **Changes made while the library is away.** The clerk keeps progress
  marks and wishes in a queue beside the person's copy. They merge under the
  rules of [State that follows the person](person-state.md) when the library
  returns. Withdrawing consent deletes the queue with the copy.
- **Signing in.** The library checks passwords and passkeys, so they cannot
  be checked while it is away. When a person agrees, each signed-in device
  makes a key and gives the clerk its public half. A device that was never
  linked waits until the library returns. Ending a session at the library
  revokes the device's key.

### 10. What the service keeps and can read

It keeps the account's email address, the subscription's state, each
library's id, host name and secret hash, and monthly totals of requests
and connected time. For each person who agreed to the hosted clerk, it
also keeps the copy in section 9.

It never stores or logs request paths, bodies, cookies, audio or client
addresses, and the relay stores no titles. Invocation logs are off and
responses are not cached. Rate limits count client addresses without
storing them, as the sign-in relay does.

A relay ends TLS, so it can read what it carries: sign-ins, page loads,
and everything a player app sends and plays. The clerk's copies are
readable too. The setup screen and the account site say so, and nothing
calls the service end-to-end encrypted.

### 11. When a subscription ends

The address keeps working to the end of the paid period, or for a grace
period after a failed payment. After that the relay answers with a plain
page that names no library and no person, and the hosted clerk's copies
are deleted. Changes still waiting in the clerk's queue are deleted with
them, because the library can no longer collect them. The account site and
the clerk's pages say so before the end date.

The install keeps working at home, with every file and setting, and the
Owner can switch to any other ingress provider. A name and number are
never given to another library, so nobody inherits links, sign-ins or
branches meant for the first one.

The free ingress providers stay, and get every improvement the hosted
relay brings to shared code.

### 12. The desktop app can be reached

The desktop app runs ingress plugins while its computer is a branch, on
the same terms as `bookclerkd`. The address works only while the app runs,
in its window or the tray, and the setup screen says so. Ingress gets a
screen in the web app, shared by every provider.

## Alternatives considered

- **Serving the web app from the account site.** One address, but it needs
  a copy of the app for each supported version, a new sign-in, and
  isolation between libraries that share an origin.
- **A name and number in one label** (`smith-2.<LIBRARY_DOMAIN>`). It keeps
  libraries apart just as well, and one ordinary wildcard certificate covers
  every library. The two-level form was preferred for how it reads.
- **The number as the host and the name as a path**
  (`2.<LIBRARY_DOMAIN>/smith/`). Libraries with the same number would share
  one origin, so one library's pages could act as a person signed in to
  another.
- **Extending the sign-in relay.** It is deliberately small and sees one
  callback at a time. Sessions and audio would change what a fault in it
  exposes.
- **One connection for the bot and the dashboard.** A fault in the free
  bot could then reach whole sessions.
- **Passing encrypted traffic through** to a certificate held at home.
  The relay could read nothing, and player apps would still work.
  Cloudflare offers raw TCP to Workers as a beta, with a data price that is
  not confirmed. It is tested later and can replace the relay's transport
  without changing this record's other parts.
- **Player apps off until an Owner turns them on.** It exposes nothing
  more by default, but an app that fails at the library's address looks
  broken.
- **Sealing the clerk's copy** with keys kept on people's devices. A breach
  would show nothing useful. It needs each device linked while the library
  is connected, search only in the browser, and still trust in the page the
  service sends. A readable copy with consent was preferred.
- **A clerk that runs only in the browser.** It has nothing to show on a
  device that has not already stored it.

## Consequences

- Three Workers, their databases and a domain need running, watching and
  supporting. The service is not deployed before it has terms, a privacy
  policy, an abuse contact and an incident plan.
- The service stores what some people read and listen to. A breach or a
  legal order could reach it, so the privacy policy covers it and an
  independent security review includes the clerk.
- The account site, the relay and the clerk are untrusted-input boundaries. Each
  ships sans-IO parsers, a seed corpus, a replay test and fuzzing, and is
  listed in [Fuzzing](../contributing/fuzzing.md).
- Renaming the session cookies signs everyone out once.
- A name and number, once used, are spent. A popular name reaches higher
  numbers, and the highest number in use sets how many certificate entries
  are needed.
- Two addresses can differ only in their number, so a mistyped number can
  open another library's sign-in page. A passkey cannot be used there,
  because the host ties it to one full host name. A password can: until the
  domain is on the Public Suffix List, many password managers treat every
  library as one site and may offer a password saved for another. The
  sign-in page therefore shows the library's own address, and setup
  recommends passkeys.
- Payment runs on the payment provider's own pages. The account site
  accepts only signed notices from it.
