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
   deletes the Worker's row. Personal recommendations, library searches and achievements are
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
   Personal recommendations and searches defer before checking links.
   Each confirmation writes a fresh UUID to the link's `request_id` slot,
   which holds the pending request only until confirmation. The first
   private command on an older confirmed row assigns a UUID only if the
   slot is still empty. A concurrent change stops the handoff.
   Routing passes that UUID to the object, which checks it before sending
   a private question and again before showing books. The UUID stays out of
   library frames. A link renewed in the same millisecond still invalidates
   the old answer. Unversioned questions pending at upgrade are declined.
   A failed check produces a private error. A late check cannot overwrite it.
   Removing a library closes its pending notes as offline.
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
    server stays a server command. Answers for one person disappear after a
    while everywhere but in their direct messages with the bot, where nobody
    else reads along. There they stay, like any other message. The bot reads
    commands only, never plain messages.
16. **It serves book clubs without a library.** In a club's server most
    members run no library, and those who do belong to different ones. The
    club commands therefore answer every member, need no pairing, and take
    their books from the [global catalog](global-catalog.md). Members
    nominate, a manager starts the vote and settles it, and Discord's own
    poll holds the votes. A book the catalog lacks is nominated by title and
    author. `/recommend` with a query shows books from the catalog's search.
    Genres they share with what the server nominated and picked move them up.
    That is the club's shared list, not a record of anyone's taste. Linked
    members' tastes count as decision 19 says.
    A nomination from a command or button normally confirms in the channel.
    If the lookup or write takes more than 600 ms after the command check,
    the bot defers privately so a refusal stays private. After editing the
    private receipt, it can announce an accepted book once with a
    [follow-up message](https://docs.discord.com/developers/interactions/receiving-and-responding#create-followup-message).
    If Discord refuses delivery, the book still appears in `/nominations`.
    Each step has a four-second limit.
    A timed-out lookup cannot add a book. If a write cannot be confirmed,
    the bot directs the reader to check the list before retrying.
17. **A club's list and who takes part are the exceptions to decision 9.** The
    database keeps
    a server's current nominations and its last 200 picks. Who nominated a
    book is needed for the limit per person and for taking it back, so it is
    kept until the book is in a vote and then deleted. `/forget` takes a person's
    nominations off every list. `/clearclub` deletes everything of a server,
    and so does the daily clean-up once Discord says the bot is no longer in
    it. A nomination or a vote nobody settles is deleted after
    180 days.
18. **The bot limits what it asks the catalog.** It calls the catalog's
    Worker over a private binding, past the public sign-in and its limits.
    The bot counts instead: 120 suggestions and 6 global searches or themes a minute per
    person, 300 questions a minute per server, and 50,000 a day in all.
    Suggestions, global searches and themes may use 40,000 of them, and a ranked search
    counts as five, so a chosen book can still be nominated. Past a limit nothing is suggested, and
    nominating by title and author still works. If the command limit check
    fails or takes more than a second, the bot makes no library or catalog request. A
    generic refusal follows the public visibility of `/book` and `/series`
    and stays private for other commands. Autocomplete has a separate 1.8 second
    deadline for all reads together.
    After deferring a global search or theme, the bot allows 19 seconds
    for all reads including link selection and rate limits. A cold ranked
    search may use up to 18.5 seconds. An identifier lookup retains its
    eight-second limit. Late book details or club taste scores cannot
    discard a successful ranking. This leaves ten seconds for up to four
    Discord edits of 1.75 seconds each and three seconds of retry delays.
19. **Linking is the choice to help a club choose.** A linked member's taste
    may move a theme's recommendations in a server where they use the bot.
    Linking is the opt-in for that one use, so the bot says it before a person
    confirms their code. `/taste` turns it off for all their libraries, and
    nothing is asked about them then. Decision 10 still covers everything
    that is about a person or sent to them unasked.
20. **Anyone can ask how a recommended book suits them.** A menu under the
    books asks the person's own library, with its exact match, whether it has
    the book, the lowest price for them and a store's audio sample. Only they
    see the answer. It is their library and their question, so it needs no
    further choice. A library answers one question after the other, so it gets
    one of these at a time and leaves the price out when the stores need more
    than 5 seconds.
21. **Separate shared books from library browsing.** Always request a
    public reply for `/book`. Render only the strongest catalog match and
    its public offers. Read no links or personal prices on this path.
    **My access & prices** starts a new private interaction for the reader
    pressing it. The private search form and legacy `/search` stay private
    in every scope. Automatic selection uses the library in decision 6.
    Only an explicit global choice or a successful check finding no link
    sends that form's text to the catalog. A pending link with no confirmed
    alternative, a failed check or an offline library cannot cause fallback.

22. **Open a selection privately.** A public work ID can be reused by
    different readers. A fresh response belongs to the reader pressing
    the control. Resolve their link again before showing their library's
    answer. A private library result carries a short-lived sealed selection
    for that patron. The library checks the current patron's access again.
    A holding suppresses shopping links and may include a sign-in link to
    the library's public HTTPS book page. Exact audiobook offers distinguish
    connected member prices from public prices.
23. **Keep podcast search separate.** The help forms follow the same rules
    as their slash commands. `/podcasts` asks only the catalog's selected show
    or episode collection. Servers see the query and initial results.
    Private details use public metadata and
    approved directory links. The bot never needs feed credentials or media.
24. **Fetch public media by catalog ID.** The Worker attaches a bounded
    Open Library thumbnail when available. Public price lookups send only
    the selected public edition's ISBN and storefront parameters to Apple
    or Google. Google also receives the service key when configured. Search
    text, library results and personal offers stay out of these requests.
    Prices without reliable edition and currency evidence are omitted.
25. **Page through the results without storing a search.** Use Discord's
    Components V2 to keep each cover, summary and **Details** button
    together. Show three global search matches per page and up to five
    recommendations together. The menu holds up to ten distinct public
    work IDs. For another page, read those IDs from the bot's own message
    in the signed interaction and fetch only that page.
    This costs one catalog read and keeps the original order even if the
    index changes. Never recover a query or a private library selection
    from the message. Search pages and each book selection get separate
    private replies. A late response cannot replace a newer choice. When
    a club member chooses **Nominate…**, the form offers the original list.
    Submitting it runs the usual nomination checks. Browsing alone makes
    no change to the club.
26. **Keep the controls when presentation fails.** The initial deferred
    reply sets visibility. Only the final edit chooses Components V2,
    since Discord makes that choice permanent. If Discord rejects the
    layout, retry with text and controls on the same reply. A timed-out
    cover read or refused upload can use the public Open Library URL
    built from the same numeric ID. For podcasts, the catalog and bot
    both check the host and static image path before Discord can display
    the artwork. Neither Worker needs to fetch a publisher's image.
    For TWiT accept only the static audio and video album art paths,
    including escaped spaces in the show folder.
27. **Pass the original query through unified search.** `/recommend`
    accepts arbitrary catalog queries and recognizes identifiers. Only
    the private service call asks for recommendation handling. For a
    few complete phrases the catalog expands the query for semantic
    retrieval. For those combinations check both concepts in titles,
    genres and descriptions on up to eight candidates. Prefer explicit
    evidence of cult status for `cult classic sci-fi`. Leave quoted and
    filtered searches alone. Keep the reader's wording visible.
28. **Make the audience clear before asking for a query.** In a server
    `/recommend` without a query opens a required form. Ask Discord
    to show the submitted query and its suggestions in the channel. A
    user installation alone can do that where Discord permits
    [Use External Apps](https://docs.discord.com/developers/topics/permissions).
    Only a server installation enables nominations and club preferences.
    Private picks remain available from **Link your library** in `/help`
    and from `/recommend` without a query in a direct message.
29. **Follow a clear title match.** For an exact top-scoring title or
    a series supported by two top results with the same credit, allow
    one more search with a normalized title and author. Count it against
    the usual limits and reserve time for metadata. Keep results by the
    same author, prefer sequels in reading order and avoid repeated
    editions and boxed sets. The original hits are available if the extra
    search fails. Quoted and qualified requests keep their original scope.
30. **Show all known formats together.** One work view gives the series,
    genres, formats and recording information. A longer synopsis and the
    edition notes use Discord's [collapsible component](https://docs.discord.com/developers/components/reference#collapsible).
    Expanding them is local to the reader. A confirmed holding suppresses
    every shopping link. Otherwise group links by format, prioritizing
    connected audiobook quotes and verified public prices. Check at most
    one public audiobook ISBN and one ebook ISBN in parallel. Keep each
    format's identifiers together. An ISBN search on Downpour for audio,
    Google Play for ebooks or ThriftBooks for print and audio CDs makes
    no stock or price claim. An ISBN without a known format can support
    a ThriftBooks search only. Add no referral or reader identifiers.
31. **Fill an empty episode list on demand.** If a public show has no
    indexed episodes but has an Apple Podcasts number, the deployed
    bot can ask `itunes.apple.com` for up to ten recent episodes. Only
    the public show number and fixed lookup parameters go to Apple.
    Recheck the public listing when an episode is selected. This leaves
    catalog search and its index unchanged. No request goes to a
    publisher's feed or transcript server.
32. **Keep shared messages stable.** Post the static guide, invitation,
    club activity, nonempty lists, polls and winners to the channel.
    Account actions, setup and manager controls are private. Open a
    help topic or podcast in a new private response unless the signed
    message belongs to the app and is already private, or the reader
    is talking directly to the bot. Never edit a shared list on a tap.
    See [command visibility](../../tools/discord/README.md#who-sees-each-command-in-a-server).

33. **Resolve one series at a time.** Start with ranked catalog results,
    including book titles. Use the strongest supported membership to
    make one bounded series field search. Reuse the existing budget and
    deadline. Sort known positions, keep unknown ones separate and show
    the count found. Share up to five volume cards, with a menu for
    all matches. A private continuation reads only the work IDs in
    the selected window of that menu. On middle pages share the first
    heading with the first book so the two navigation buttons and menu
    fit alongside five covers. Every selection opens privately. If
    membership cannot be confirmed, share the best general book match.

### How a book goes with a patron

A library answers both questions through one host call,
`env.DISCOVER.matches` ([plugin library bindings](plugin-library-bindings.md)).
It compares the book's text with the patron's taste as Discover does. An
administrator approves it as a permission of its own, and the plugin works
without it.

For a club, little leaves the library and nothing stays:

- The bot can't ask Discord who is in a server without a privileged intent. It
  counts someone as a member for 90 days after they last typed a command there,
  and only if they linked a library and left `/taste` on. The database keeps
  that server, that person and the day.
- For one answer it asks at most 12 members, at most 4 of one library, chosen
  at random, and one library at most 10 times a minute.
- The plugin sends one word per book: likely (a match of 80 or more), unlikely
  (below 40), neutral or unknown. It sends neither the match nor whether the
  library has the book. In one library of 1,750 works, 44% of its owner's own
  books and 14% of the others reach 80. The 40 is a guess.
- A book's place changes only when at least three members gave a word other
  than unknown. The answers are averaged in memory and dropped.
- The bot never says whose taste counted, how many people's did, or that any
  did.

The match can't be hidden from someone who sets out to find it. A person who
controls two linked accounts could compare answers and guess the third
member's rough opinion of a book. They would have to know who the third is,
which the bot does not tell.

Books come from the global catalog, which names an ASIN and an ISBN of an
audio edition when it knows one. "In your library" is told by these alone,
so another edition can be missed.

The Worker and plugin support linking by code, pairing, new book posts
and private searches and picks. The Worker also serves book clubs
(decisions 16 to 20), global searches, recommendations and podcast
browsing (21 to 31). Joining from Discord and achievements follow in
that order.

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
