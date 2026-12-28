# ADR: Direct connections over WebRTC

- **Status:** Accepted (2026-12-27). Not implemented.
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
exchange and the traffic of connections that fail. TURN is WebRTC's own
answer to the second: a relay that passes on the encrypted packets and
cannot read them.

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

### 1. Direct over IPv6, then IPv4, then TURN, then the public address

A page opened at the library's public address loads over that address, as
today. Once the person is signed in, the page opens a WebRTC connection:
direct where both networks allow it, through TURN where they do not. IPv6
is preferred to IPv4, because phones on mobile networks often have an IPv6
address that nothing translates.

That order ranks the paths. It is not a series of waits: every path is
tried at the same time, and the page uses the first one that works, TURN
included. While it uses TURN it keeps trying for a direct path in the
background and moves new requests there when one opens. When a path dies,
it goes back to TURN and starts again.
[Tailscale works the same way](https://tailscale.com/blog/how-nat-traversal-works).

| Path | Carries |
| --- | --- |
| Direct | Requests and audio |
| TURN | Requests and audio, still encrypted between the page and the install |
| Public address | Page loads and sign-in, and requests while no WebRTC connection is open |

Requests move between paths without the rest of the web app knowing.
Audio has one more rule, in section 5.

The host provides this, not a plugin, so it works with every relay
provider: the hosted relay, a relay in the person's own account, and
ngrok. An install that is already reachable directly does not need it.

### 2. The offer is an ordinary signed-in request

`POST /api/direct/sessions` carries the page's WebRTC offer and answers
with the install's. It is an ordinary route behind the ordinary session
check, so it crosses any relay without a new message in the relay
protocol, and the relay needs no signaling code.

Each side sends the addresses it has at once. The page posts later ones to
`/api/direct/sessions/{id}/candidates` as it finds them, and the answer
carries any new ones the host found. Waiting for all of
them first took about six seconds in the prototype, and the connection
itself took 0.05. The same route lets a phone that changes networks repair
its connection. A caller who is not signed in gets no answer, so knowing a
library's address does not reveal where the home is.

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

### 5. TURN is the audio fallback

At a [hosted address](hosted-dashboard.md), the web app's audio never uses
the public address, and the host refuses its audio routes there. When no
WebRTC connection opens, not even through TURN, the page says that audio
cannot play on this network.

At an address from a provider the operator runs or signed up for, audio
may still fall back to the public address, as it does today. Nobody but
that operator chose the relay that would read it.

The page's browser is the TURN client, so the host needs none. Before the
offer, a signed-in page asks `GET /api/direct/servers` for the STUN and
TURN servers to use. The credentials come from one of two places:

- the ingress provider, through an optional method on its entrypoint. The
  hosted relay's plugin gets them from the service, only for an active
  library;
- a TURN server the operator names in the settings.

Credentials are made for one session, expire within hours and are never
logged. The service caps how many a library gets and watches its monthly
data, so a leaked credential cannot turn the relay into free bandwidth for
strangers. TURN over TLS on port 443 is offered too, for networks that
block UDP.

TURN hides nothing about timing or volume: its operator sees both sides'
addresses and how much was sent.

### 6. The page keeps its requests in one place

The web app sends its requests through one module that picks the path.
Requests the browser makes by itself, for covers and audio, go through a
service worker that asks the page to fetch them over the direct
connection.

When the page does not answer in time, the service worker fetches covers
from the public address. For audio at a hosted address it has only what
the device already saved.

So the page downloads ahead: while it is awake, it saves at least the next
hour of the open book on the device, and the service worker plays from that
copy. A locked phone that pauses the page then keeps playing until the copy
runs out. An hour is about 29 MB at 64 kbps and 58 MB at 128 kbps. The copy
is limited in size, belongs to one signed-in person, and is deleted at
sign-out.

The host cannot check access while a saved copy plays. So each time the
page reaches the host, it checks that the session is still valid, that the
person may still play the book, and that the file is the same one, and
deletes the copy when any of these fails. The service worker refuses a copy
that has not passed that check in the last 24 hours. A phone that is locked
or offline can therefore keep playing what it saved for up to a day after
access ends, and never more than that saved part.

The audio element keeps a plain address, so files need no repackaging and
seeking still uses `Range`. The service worker answers only for the
library's own origin and is removed when direct connections are turned off.

### 7. The host owns the UDP sockets, and no port is opened

The host opens one UDP socket for IPv4 and one for IPv6, for all direct
connections, only while they are on and an ingress address is active. It
drops packets that belong to no connection it agreed to. Plugins still
have no UDP.

Bookclerk never asks a router to open a port, with UPnP, NAT-PMP or PCP,
and never tells people to forward one. An open port lets anyone on the
internet reach the home, which is what these connections avoid. Instead,
both sides send first, and each router lets in only answers.

The host sends as soon as it has the phone's addresses, without waiting
for a packet from the phone. Some home routers use a new outside port for
every destination, so the port a STUN server sees is of no use to the
phone. When the host sends first, the phone answers the port it sees. A
test covers a host that has to send first.

The endpoint is a new crate, `bookclerk-direct`, over
[str0m](https://github.com/algesten/str0m): a Rust WebRTC implementation
that does no networking of its own, so tests and fuzzers drive the code
the host runs. It uses AWS-LC, the crypto library the workspace already
uses for TLS. Finding the install's outside address with STUN is the
caller's job, so that is part of the crate.

### 8. Devices remember the install's key

The library gets an Ed25519 signing key, made once and sealed in its
database. The host signs both sides' certificate fingerprints with it and
returns the signature with its answer. The page checks it against the key
that device saw first, and refuses the connection when the key changed.

This stops a relay that turns hostile later from joining connections of
devices that already know the library. It does not protect a first visit.
It also does not protect against altered web app code, because the page
itself comes through the relay.

### 9. What the relay can still see

The relay cannot read what a direct or TURN connection carries: titles,
searches and audio. It does see the sign-in and the session cookie, which
still cross the public address.

That is protection against reading along, not against a relay that attacks.
A hostile relay could use the cookie to act as the person: read the library
through the public address, or open a direct connection of its own and
fetch audio. The device's key check in section 8 does not stop that,
because it proves the host to the page and not the page to the host. The
setup screen and the docs say so, and nothing calls the service end-to-end
encrypted.

Hiding those as well needs three changes: a first connection that uses
only TURN, made before sign-in, so the home address stays hidden; sign-in
over that connection; and a key kept on the device in place of the
cookie. That is a separate record, written after direct connections are measured.

### 10. The operator can choose

A setting has three values: `off`, `prefer` (WebRTC, with the fallbacks
in section 1) and `require`. With `require`, the public address serves
only the web app's files, sign-in, sign-out and the routes that open a
connection (`GET /api/direct/servers`, and `POST` to
`/api/direct/sessions` and its `candidates`), and the page says when it
cannot connect. Apps and branches that do not speak WebRTC cannot use the
library from outside in that mode.

### 11. Measure before the rest is built

A prototype answers these questions before any of this is merged:

1. Does a book keep playing for an hour on a locked iPhone and a locked
   Android phone, from audio saved ahead?
2. Do Safari, Chrome and Firefox seek correctly through the service
   worker?
3. How often is a connection direct, through TURN, or impossible, from
   home, mobile, office and hotel networks, and how long does it take?
4. What happens to playback when a phone moves between Wi-Fi and mobile
   data?
5. What does the TURN provider bill for a known amount of audio?

If the first two fail, this record is revised before anything is built.
Sending a phone's audio through the hosted relay is not a silent way out,
because the relay could read it.

#### First results

On 2026-12-27, one iPhone was tested with one home, whose router uses a
new outside port for every destination on both IPv4 and IPv6. No port was
open.

| Phone's network | Host offers | Result |
| --- | --- | --- |
| Home Wi-Fi | IPv4 | Direct |
| Mobile data (IPv6 network) | IPv4 | TURN, 2 of 2 |
| Mobile data (IPv6 network) | IPv4 and IPv6 | Direct, 6 of 6; 5 confirmed over IPv6 |

- **Locked screen.** Audio kept playing with nothing lost: 65 seconds from
  saved audio, and about two minutes with the page hidden and nothing
  saved ahead, though part of the book was already loaded. The hour in question 1 was not run.
- **Saving ahead.** About 74 minutes of audio at 64 kbps were saved in 30
  seconds through TURN.
- **Seeking** worked in Safari on the phone and in Chromium on a computer.
- **A path can die while it still looks connected.** The page now gives up
  on a request after six seconds without data, and the old connection's
  failure must not close a newer one.

Still open: an hour with the screen locked, Android, Firefox, other
carriers, direct over IPv4 from outside, a phone that changes networks
while it plays, and what TURN bills.

## Alternatives considered

- **Audio through the hosted relay when a direct connection fails.** It
  needs no page code, so it is kinder to a locked phone, but the relay
  could read the audio.
- **A WebRTC audio track.** It suits calls: it is encoded again as Opus,
  arrives in real time and drops what is late. A book needs its own file,
  seeking and listening speed.
- **Feeding the player from the page** (Media Source Extensions). It works
  without a service worker, but many book files need repackaging first and
  playback stops as soon as the page is paused.
- **A forwarded port or UPnP.** It would make more connections direct, and
  leave the home open to anyone. TURN covers those networks instead.
- **Guessing ports.** Opening hundreds of ports on one side while the other
  tries random ones can get through one difficult router, but a web page
  cannot do its half well, and it fills the router's connection table.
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
- The ingress entrypoint gains an optional method, in `plugin.capnp` and
  every SDK.
- The web app stores audio on people's devices, within a limit.
- TURN data costs money above the provider's free allowance, so usage for
  each library is measured and capped.
- A STUN server sees the install's address. The server is a setting.
- Player apps and branches keep using the public address, where a relay can
  read them ([Hosted dashboard](hosted-dashboard.md#8-player-apps-use-the-relay-on-by-default)).
