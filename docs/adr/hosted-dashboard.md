# ADR: Hosted dashboard

- **Status:** Proposed
- **Date:** 2026-12-26
- **Related:** [Ingress plugins](ingress-plugins.md),
  [Direct connections](direct-connections.md),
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

### 1. A front door and a relay

| Part | Address | Holds |
| --- | --- | --- |
| **Account site**, `bookclerk-account` | `my.<DOMAIN>` | Accounts, subscriptions and the list of linked libraries |
| **Hosted relay**, `bookclerk-relay` | One host name for each library, on a domain of its own | Each library's connection, and nothing after it closes |

They are separate Workers. The relay learns from the account site whether
a library is active, and never handles account or payment details. Both run
in a Cloudflare account of their own, so a limit or a suspension there
does not reach the website, the sign-in relay or the catalog.

### 2. The install serves the web app

The relay passes requests to the install, which serves its own web app at
its own host name. The web app always matches the install's version, and
passwords, passkeys, single sign-on and permissions work as they do today.

The account site never shows a library's contents. It links to it.

### 3. Libraries live on a separate domain

Library host names are never under `<DOMAIN>`. Each install serves its own
pages, so a browser that blocks one harmful install must not block the
project's site, and a library must not share cookies or passkey scope with
the account site.

Libraries on one domain can still set cookies for each other's parent. The
host therefore names its session cookies with the `__Host-` prefix on
every `https` address, which a browser accepts only from the exact host.
The domain is offered to the Public Suffix List once it qualifies.

### 4. Two sign-ins

The Bookclerk account covers the subscription and the list of libraries.
It gives no access to a library: the library's own sign-in does that, and
only its Owner decides who has one. People who use a library need no
Bookclerk account.

### 5. A new ingress plugin, sharing the relay's code

`bookclerk_relay` is an ingress plugin of the relay kind. It speaks the
protocol the Cloudflare relay plugin speaks, from one shared source, so
the host needs no new binding and both relays get each fix.

The protocol changes in one way. Today a socket is busy until its answer
has been sent, so six sockets serve six requests. A socket only carries
short notices, so one socket will announce many requests at once. The
relay caps requests for each library and keeps part of the cap for
requests that are not audio, so streams cannot crowd out pages.

### 6. Linking a library

1. The install makes a 32-byte secret, registers its SHA-256 with the
   relay and gets a random library id.
2. The install shows a short code, good for one use and ten minutes.
3. The Owner types the code at the account site and picks a name.
4. The install signs in with its id and secret when it dials out.

The id, the secret check and their parsers are the ones the Discord bot's
Worker uses, moved to a shared folder. The connections stay apart: a chat
bot asks narrow questions, and a dashboard carries whole sessions.

Turning the address on changes the library's public origin, so passkeys
made for an earlier address stop working there. The host refuses the
change until an Owner has another way to sign in, and says what will stop.

### 7. Direct connections carry most traffic

[Direct connections](direct-connections.md) are on by default at a hosted
address, and the relay is the fallback. The hosted relay works without
them, so it ships first.

### 8. What the service keeps

It keeps the account's email address, the subscription's state, each
library's id, host name and secret hash, and monthly totals of requests
and connected time.

It never stores or logs request paths, bodies, cookies, titles, audio or
client addresses. Invocation logs are off and responses are not cached.
Rate limits count client addresses without storing them, as the sign-in
relay does.

A relay ends TLS, so it could read what it carries. The setup screen and
the account site say so.

### 9. When a subscription ends

The address keeps working to the end of the paid period, or for a grace
period after a failed payment. After that the relay answers with a plain
page that names no library and no person.

The install keeps working at home, with every file and setting, and the
Owner can switch to any other ingress provider. A host name is never given
to another library, so nobody inherits links, sign-ins or branches meant
for the first one.

The free ingress providers stay, and get every improvement the hosted
relay brings to shared code.

### 10. The desktop app can be reached

The desktop app runs ingress plugins while its computer is a branch, on
the same terms as `bookclerkd`. The address works only while the app runs,
in its window or the tray, and the setup screen says so. Ingress gets a
screen in the web app, shared by every provider.

## Alternatives considered

- **Serving the web app from the account site.** One address, but it needs
  a copy of the app for each supported version, a new sign-in, and
  isolation between libraries that share an origin.
- **Extending the sign-in relay.** It is deliberately small and sees one
  callback at a time. Sessions and audio would change what a fault in it
  exposes.
- **One connection for the bot and the dashboard.** A fault in the free
  bot could then reach whole sessions.
- **Passing encrypted traffic through** to a certificate held at home.
  Cloudflare offers raw TCP to Workers as a beta. It would hide the
  fallback's traffic from the relay and can replace the relay's transport
  later without changing this record's other parts.

## Consequences

- Two Workers, a database and a domain need running, watching and
  supporting. The service is not deployed before it has terms, a privacy
  policy, an abuse contact and an incident plan.
- The account site and the relay are untrusted-input boundaries. Each
  ships sans-IO parsers, a seed corpus, a replay test and fuzzing, and is
  listed in [Fuzzing](../contributing/fuzzing.md).
- Renaming the session cookies signs everyone out once.
- A name, once used, is spent.
- Payment runs on the payment provider's own pages. The account site
  accepts only signed notices from it.
