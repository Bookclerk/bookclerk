# ADR: Discord bot

- **Status:** Accepted; the Worker and the plugin are built, and the Worker
  has a deploy workflow
- **Date:** 2026-12-26
- **Related:** [Event delivery model](event-delivery-model.md),
  [Plugin activity bindings](plugin-activity-bindings.md),
  [Plugin library bindings](plugin-library-bindings.md),
  [Notifications](notifications.md),
  [Global catalog](global-catalog.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

Patrons want to use their library from Discord: search it, see what is new,
get recommendations and share what they finish. A bot in a server needs one
application registered with Discord, and Discord delivers its commands to
one public `https` address or to one long-lived gateway connection.

A Bookclerk library often has no public address, and asking every operator
to register an application of their own is not acceptable. The project pays
for anything it hosts, so the hosted part must cost almost nothing per
library.

What a patron reads is personal. A hosted service in the middle must not
learn it, and posting it in a server must be the patron's own choice.

## Decision

1. **One hosted bot, on its own Worker.** `bookclerk-discord`
   (`tools/discord`) is the one Discord application's endpoint. It is apart
   from the global catalog's Worker, so a leaked bot token or a fault in one
   does not reach the other. Discord posts signed interactions over HTTP.
   The bot opens no gateway connection, asks for no privileged intent and
   reads no chat messages.
2. **A library dials out.** A Discord plugin on each library holds one
   WebSocket to the Worker through `env.SOCKETS`. The host sends its
   heartbeat while the plugin sleeps, and Cloudflare answers it while the
   library's Durable Object hibernates, so an idle library costs neither
   side anything but the heartbeat.
3. **A library makes its own secret.** It registers the SHA-256 of 32
   random bytes and gets a random id. It signs in with both in the
   `Authorization` header. What the Worker stores can't sign anyone in. This
   part (`library-key.ts`) knows nothing about Discord, so another Worker
   that libraries dial out to can use it.
4. **The library decides, the Worker routes.** The Worker keeps which
   Discord ids linked which libraries and which channel a server is paired
   with, in D1. The library's own list of links is the authority: it checks
   the person and their role for every question, and its "not linked"
   deletes the Worker's row. Recommendations, search and achievements are
   worked out on the library.
5. **Linking starts in Bookclerk, with a code.** The library makes a code
   of 8 Crockford base-32 characters and registers its hash. It works once,
   for 10 minutes. Typing it in Discord shows the library's name and asks to
   confirm before anything is linked, so a code sent by someone else can be
   recognized. Then the library is asked, and only its yes links. The same
   kind of code, confirmed by someone with the Manage Server permission,
   pairs a server.
6. **Several libraries.** A person may link up to 10 and choose a default.
   In a paired server, a command goes to that server's library if the person
   linked it. A server is paired with one library, and one library may pair
   up to 10, which is as many as it can post to in a minute.
7. **Libraries send facts, the Worker writes messages.** A library sends
   titles, names, running times and counts. Every such word is reduced to
   one line of plain text with all punctuation escaped, mentions are off in
   every message, and link previews are off. A new book is a card with its
   cover, shown only from the image servers of known stores, so a library
   can't make Discord fetch an address of its choosing. A library can post
   only in a channel paired with it.
8. **Nothing is held open for an answer.** An interaction gets its first
   answer at once. A question waits in the library's object with the
   interaction's token, for at most 20 seconds, and the answer is edited in.
   A silent or offline library is reported as such.
9. **Little is kept, nothing is logged.** The database holds ids, library
   names and code hashes. Searches, a library's books and messages pass
   through and are never stored or logged. `/unlink` ends a link, `/forget` deletes a
   person's rows, also a link whose library has not agreed yet, a library can delete itself, and one that has not
   connected for 180 days is deleted. A registration that never connects is
   deleted after a day.
10. **Sharing is opt-in, enforced by the host.** Recently added books name
    no patron, so an administrator turns them on by pairing a server.
    Anything about a patron (a finished book, an achievement, a
    recommendation sent unasked) stays off until that patron turns it on in
    Bookclerk, and the host withholds it from the plugin until then. This
    follows [Notifications](notifications.md), where personal items never go
    to a shared channel by default.
11. **An integration plugin, not a notifier.** Only a plugin whose one
    family is `integration` sleeps today. The bell's notifications by direct
    message can follow when a plugin with both families can sleep.
12. **The host stays free of Discord.** Linking by code, invitations with a
    role the host fixes, and opted-in achievements arrive as general plugin
    capabilities, in all three SDKs.

13. **New books are posted together, once.** The plugin notes each acquired
    book and makes one post per server every 15 minutes, so a large import
    is one message. A post keeps its id until the Worker confirms it, and
    the Worker remembers the last 100 ids of a library, so a repeat posts
    nothing.
14. **The library's secret is in the plugin's own database.** Bookclerk has
    no sealed storage that a plugin can write to, and a secret the operator
    pastes would undo decision 3. The database file is as private as the
    library itself. Who reads it could answer as this library on Discord,
    and nothing else. It is only written as part of its `Authorization`
    header, a form that log redaction blanks, and the host registers the
    credential with redaction each time a plugin opens a socket with one. A library the Worker no longer knows registers again.
15. **It works without a server.** The commands can also be installed to a
    person's own Discord account and used in a direct message. Connecting a
    server stays a server command.
16. **It serves book clubs without a library.** In a club's server most
    members run no library, and those who do belong to different ones. The
    club commands therefore answer every member, need no pairing, and take
    their books from the [global catalog](global-catalog.md). Members
    nominate, a manager starts the vote and settles it, and Discord's own
    poll holds the votes. A book the catalog lacks is nominated by title and
    author. `/recommend` with a theme shows books from the catalog's search.
    Genres they share with what the server nominated and picked move them up.
    That is the club's shared list, not a record of anyone's taste.
17. **A club's list is the one exception to decision 9.** The database keeps
    a server's current nominations and its last 200 picks. Who nominated a
    book is needed for the limit per person and for taking it back, so it is
    kept until the book is in a vote and then deleted. `/forget` takes a person's
    nominations off every list. `/clearclub` deletes everything of a server,
    and so does the daily clean-up once Discord says the bot is no longer in
    it. A nomination or a vote nobody settles is deleted after
    180 days.
18. **The bot limits what it asks the catalog.** It calls the catalog's
    Worker over a private binding, past the public sign-in and its limits.
    The bot counts instead: 120 suggestions and 6 themes a minute per
    person, 300 questions a minute per server, and 50,000 a day in all.
    Suggestions and themes may use 40,000 of them, and a search by theme
    counts as five, so a chosen book can still be nominated. Past a limit nothing is suggested, and
    nominating by title and author still works.
19. **Linking is the choice to help a club choose.** Once libraries can
    answer for it, a linked member's taste may count toward a theme's
    recommendations in a server where they use the bot. That is the one use decision 10 does not
    ask about again, so the page that links an account has to say it first.
    The library compares the books itself and answers only likely, neutral
    or unlikely. The bot never says whose taste counted, how many people's
    did, or that any did, and uses it only when at least three members
    answer.

Built so far: the Worker, linking by code in the plugin ABI, the plugin,
with linking, pairing, `/search`, `/recommend` and posts of recently added
books, and the club commands (decisions 16 to 18). Linked members' taste
(decision 19) waits for a way to ask a library about a list of books. Joining from Discord and achievements follow in that order.

## Consequences

- An operator installs a plugin and types a code. They register nothing with
  Discord and open no port.
- The hosted part grows with commands and heartbeats, not with libraries'
  size. At Cloudflare's prices of December 2026, 10,000 libraries with a
  heartbeat every five minutes and 20 commands a day each add about $1.50 a
  month to the plan the project already pays for.
- The Worker is a single point of failure for Discord only. A library works
  as before without it.
- The Worker sees what people type to the bot and what the library answers
  while passing it on. The [privacy page](https://bookclerk.app/privacy#discord)
  says so.
- Someone who took over the Worker could ask libraries questions as any
  linked patron and post in paired channels. They could not sign in to a
  library, change its settings or make an administrator, because the
  protocol has no such message.
- Discord tells a bot without a gateway connection neither that a poll ended
  nor that it was removed from a server. A manager therefore asks for the
  result with `/pick`, and a server's list can outlive the bot there by days.
- One bot shares one rate limit and one reputation with Discord. The Worker
  limits each library's posts and stops trying a channel for an hour after
  Discord refused it.
