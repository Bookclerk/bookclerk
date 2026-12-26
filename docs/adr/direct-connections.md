# ADR: Direct connections over WebRTC

- **Status:** Proposed
- **Date:** 2026-12-26
- **Related:** [Ingress plugins](ingress-plugins.md),
  [Hosted dashboard](hosted-dashboard.md),
  [Playback](playback.md),
  [First-party identity](first-party-identity.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

An install behind a home router gets a public address from a relay: the
install dials out, and the relay passes each request back over that
connection. It works on every network, with two costs. The relay carries
every byte, audio included, and it ends TLS, so it can read what it
carries.

Browsers can also connect to a home install directly. WebRTC finds a path
through most home routers without a forwarded port and encrypts it between
the two ends. It needs a way to exchange a short offer and answer first,
and it does not work on every network, so something must carry both the
exchange and the traffic of connections that fail.

WebRTC brings limits of its own:

- A peer connection exists only in a page, never in a service worker. A
  phone may pause the page when its screen locks, which is how people
  listen to books.
- Connecting tells each side the other's network addresses.
- Whoever carries the offer and answer can put itself in the middle,
  unless each side can check the other's key
  ([RFC 8827, section 9.1](https://www.rfc-editor.org/rfc/rfc8827.html#section-9.1)).
- It runs over UDP, which plugins cannot use.

## Decision

### 1. Direct first, the public address as the fallback

A page opened at the library's public address loads over that address, as
today. Once the person is signed in, the page tries a direct connection.
Requests move to it when it opens, and go back to the public address when
it fails or closes. Nothing in the web app depends on which path carried a
request.

The host provides this, not a plugin, so it works with every relay
provider: the hosted relay, a relay in the person's own account, and
ngrok. An install that is already reachable directly does not need it.

### 2. The offer is an ordinary signed-in request

`POST /api/direct/sessions` carries the page's WebRTC offer and answers
with the install's. It is an ordinary route behind the ordinary session
check, so it crosses any relay without a new message in the relay
protocol, and the relay needs no signaling code.

Each side sends all of its candidate addresses in that one exchange. A
caller who is not signed in gets no answer, so knowing a library's address
does not reveal where the home is.

### 3. A connection belongs to one session

The host ties each connection to the session that asked for it. Requests
on it act as that session and carry no cookie. The host checks the session
again on the live socket's schedule, and closes the connection when the
person signs out, is removed or loses the session.

Requests on a direct connection reach the router as their own listener
kind, `direct`, with the rules of `tunnel`: the same exposure setting, the
same refusal of operator credentials and elevation, and never loopback.
The client address is the one the connection was made with. A response
that sets a cookie is refused on this path, so sign-in and sign-out always
use the public address.

### 4. One data channel for each request

Each request opens one ordered, reliable data channel. Its first message
is a head (method, path and headers, or status and headers), and the
messages after it are the body, in chunks of at most 16 KiB. The live
socket gets a channel of its own.

Both ends stop sending when a channel's buffer is full. The host caps open
channels, bytes in flight, connections for each session and connections in
total. The head uses the limits the `ORIGIN` binding already enforces.

### 5. The page keeps its requests in one place

The web app sends its requests through one module that picks the path.
Requests the browser makes by itself, for covers and audio, go through a
service worker that asks the page to fetch them over the direct
connection.

When the page does not answer in time, the service worker fetches from the
public address instead. A locked phone that pauses the page then keeps
playing through the relay. The audio element keeps a plain address, so
files need no repackaging and seeking still uses `Range`.

The service worker answers only for the library's own origin, stores
nothing, and is removed when direct connections are turned off.

### 6. The host owns the UDP socket

The host opens one UDP socket for all direct connections, only while they
are on and an ingress address is active. It drops packets that belong to
no connection it agreed to. Plugins still have no UDP.

The endpoint is a new crate, `bookclerk-direct`, over
[str0m](https://github.com/algesten/str0m): a Rust WebRTC implementation
that does no networking of its own, so tests and fuzzers drive the code
the host runs. It uses AWS-LC, the crypto library the workspace already
uses for TLS. Finding the install's outside address with STUN is the
caller's job, so that is part of the crate.

### 7. Devices remember the install's key

The library gets an Ed25519 signing key, made once and sealed in its
database. The host signs both sides' certificate fingerprints with it and
returns the signature with its answer. The page checks it against the key
that device saw first, and refuses the connection when the key changed.

This stops a relay that turns hostile later from joining connections of
devices that already know the library. It does not protect a first visit.
It also does not protect against altered web app code, because the page
itself comes through the relay.

### 8. What the relay can still see

A direct connection keeps titles, searches and audio away from the relay.
It does not hide the sign-in or the session cookie, which still cross the
public address. The setup screen and the docs say so, and nothing calls
the service end-to-end encrypted.

Hiding those as well needs three changes: a first connection made through
TURN before sign-in, so the home address stays hidden; sign-in over that
connection; and a key kept on the device in place of the cookie. That is a
separate record, written after direct connections are measured.

### 9. The operator can choose

A setting has three values: `off`, `prefer` (direct, with the fallback)
and `require`. With `require`, the public address serves only the web app's
files, sign-in and the offer route, and the page says when it cannot
connect. Apps and branches that do not speak WebRTC cannot use the library
from outside in that mode.

### 10. Measure before the rest is built

A prototype answers these questions before any of this is merged:

1. Does a book keep playing for an hour on a locked iPhone and a locked
   Android phone, and does the fallback take over without a gap?
2. Do Safari, Chrome and Firefox seek correctly through the service
   worker?
3. How often does a direct connection open from home, mobile, office and
   hotel networks, and how long does it take?
4. What happens to playback when a phone moves between Wi-Fi and mobile
   data?

If the first two fail, phones play audio through the public address and
use the direct connection for everything else.

## Alternatives considered

- **A WebRTC audio track.** It suits calls: it is encoded again as Opus,
  arrives in real time and drops what is late. A book needs its own file,
  seeking and listening speed.
- **Feeding the player from the page** (Media Source Extensions). It works
  without a service worker, but many book files need repackaging first and
  playback stops as soon as the page is paused.
- **WebRTC inside the ingress plugin.** Each relay plugin would need UDP
  and its own copy.
- **WebTransport.** A browser needs an address it can reach, which is the
  problem being solved.

## Consequences

- The host reads UDP packets from the internet. The STUN parser, the
  offer parser and the request framing each ship a fuzz target, a seed
  corpus and a replay test, and are listed in
  [Fuzzing](../contributing/fuzzing.md). WebRTC parsing in the dependency
  is fuzzed through the crate's own entry point.
- `bookclerk-direct` joins the security surface.
- The web app gains a service worker. It must never outlive the version
  that installed it.
- A signed-in person can learn the home's network address.
- A STUN server sees the install's address. The server is a setting.
- Player apps and branches keep using the public address.
