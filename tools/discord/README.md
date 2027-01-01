# Discord bot

The `bookclerk-discord` Worker is the hosted half of Bookclerk's Discord
bot. Discord posts commands to it, and each library's Discord plugin holds a
WebSocket open to it, so a library needs no public address. The design is in
the [Discord bot ADR](../../docs/adr/discord-bot.md).

> [!NOTE]
> A library links through the
> [Discord plugin](../../crates/bookclerk-plugins/optional/integration-discord/README.md).

## What is here

| File | What it does |
| --- | --- |
| `worker.ts` | Routes, registration, sign-in, and the daily clean-up |
| `library-key.ts` | A library's id, secret and registration. Knows nothing about Discord |
| `signature.ts` | Checks Discord's Ed25519 signature and its age |
| `interactions.ts`, `discovery-source.ts` | Sans-IO parsers for commands, forms, controls and the message they came from |
| `bot.ts` | What each command and button does |
| `answers.ts` | The first answer to an interaction, shared by the commands |
| `club.ts`, `clubs.ts` | The commands for book clubs, and their tables |
| `recommend.ts`, `theme.ts` | Catalog queries, ranking and club preferences for `/recommend` |
| `tastes.ts` | How recommended books go with a club's members and with the person who asks |
| `catalog.ts` | Questions to the global catalog, and the limits on them |
| `commands.ts` | The slash commands as Discord takes them |
| `frames.ts` | The protocol with libraries, and the sans-IO parser for their messages |
| `library.ts` | The Durable Object that holds one library's sockets and waiting questions |
| `routing.ts`, `migrations/` | The D1 database: libraries, links, pairings, codes and book clubs |
| `render*.ts` | Help topics, book cards, detail views, store links and escaping |
| `discovery-layout.ts` | Components V2 lists, private detail panels and plain text fallbacks |
| `render-public.ts`, `series.ts` | One shared work or series and private follow-up actions |
| `podcasts.ts`, `podcast-cover.ts` | Show and episode results, detail controls and approved artwork |
| `apple-episodes.ts` | Recent episodes for a public show without indexed episodes |
| `public-media.ts` | Bounded thumbnail attachments and public ISBN price lookups |
| `storefronts.ts` | Edition identifiers and destinations for each store and format |
| `discord.ts` | The calls to Discord's API |
| `scripts/setup.ts` | Checks the application's secrets, and registers the commands and the address with Discord, and adds the website to the application's description |

## Routes

| Route | Who calls it | What it does |
| --- | --- | --- |
| `POST /v1/interactions` | Discord | A signed command or button |
| `POST /v1/libraries` | A library | Registers with `{"name", "secretHash"}` and gets `{"id"}` |
| `DELETE /v1/libraries` | A library | Deletes itself with its links, pairings and codes |
| `GET /v1/connect` | A library | Opens the WebSocket, subprotocol `bookclerk-discord.v1` |
| `GET /robots.txt` | Crawlers | Disallows everything |

A library signs in with `Authorization: Bearer <id>.<secret>`. The secret is
32 random bytes as base64url, and `secretHash` is the SHA-256 of that text,
as base64url.

## The protocol

Messages are JSON text of at most 16 KiB. A library's heartbeat is exactly
`{"type":"ping"}`, answered with `{"type":"pong"}` without waking anything.

| From the library | What it means | Answered with |
| --- | --- | --- |
| `hello` | The library's current `name` | Nothing |
| `code` | Registers the `hash` of a linking code for a `patron` or a `server` | `done` or `refused` |
| `answer` | Answers the question with this `nonce` | Nothing, or `late` when it came after 20 seconds |
| `unlink`, `unpair` | The library ended a link or a pairing | `done` or `refused` |
| `added` | Posts recently added books in a paired server | `done` or `refused` |

| From the Worker | What it means |
| --- | --- |
| `ask` | A `question` from a Discord `user`: `search`, `recommend`, `tastes`, `suits`, `detail`, `link` or `pair` |
| `unlinked`, `unpaired` | Someone ended it in Discord. Kept for a library that is offline |
| `unreadable` | A message was not understood |

An `added` message can be sent again with the same `id`, also hours later: it
is posted once. Each book has a `title` and `authors`, and may have
`narrators`, a `series`, its `minutes` and the address of its `cover`. A cover
is shown only from the image servers in `COVER_HOSTS`.

`tastes` asks how up to 48 books of the global catalog go with a patron's
taste, and is answered with `likely`, `neutral`, `unlikely` or `unknown` for
each. `suits` asks about one book for the patron's own eyes. Its answer says
whether the library has it (`held`), and may have the match in `percent`, a
`price` (`amount` in minor units, `currency`, `url`) and the address of a
`sample`. Updated libraries may answer with separate `offers` for a
confirmed edition, labeled by store and member or public price. A holding
supersedes these offers. Both questions wait in memory only.

## Browse on Discord

Open `/help` and choose **Book**, **Series**, **Podcasts** or **Recommend**.
The forms use the same rules as the commands.

### Who sees each command in a server?

| Command | What the channel sees | What only you see |
| --- | --- | --- |
| `/help`, `/addbot` | The starter guide or invite | Help topics and forms you open |
| `/book` | The query and one work, including public store links and prices | **My access & prices** checks your own library and accounts |
| `/series` | One matching series with books in reading order, or the best matching book | Later pages and books opened from the cards or menu |
| **Private search** in `/help` | Nothing | All scopes, results, pages and selections |
| `/podcasts` | The search and first results for shows or episodes | Show details, episode lists and episode details |
| `/recommend` | Your query and up to five suggestions | The form, book details and **My private picks** |
| `/nominate`, `/withdraw` | Accepted changes | Autocomplete, refusals and status checks |
| `/nominations`, `/picks` | The shortlist or previous picks | Empty-list notices |
| `/vote`, `/pick` | The poll and the announced winner | Manager controls and preliminary counts |
| `/pair`, `/unpair`, `/clearclub` | No setup messages | Codes, confirmations and results |
| `/link`, `/unlink`, `/libraries`, `/default`, `/taste`, `/forget` | Nothing | All account actions and replies |

A paired library's new arrivals are separate posts in its chosen channel.
A public command can be visible even if you installed the bot just for
your account. Discord can keep that reply private when the server hasn't installed
the bot and you lack [Use External Apps](https://docs.discord.com/developers/topics/permissions).
Only a server installation enables club preferences and nominations.
Running `/recommend` without a query in a server opens a form that asks
for one. For personal recommendations, open `/help` and choose
**Link your library**. Tap **My private picks**. In a DM with the bot,
`/recommend` without a query still opens your private picks.

### Books

Use `/book` to share the best catalog match with everyone in the
conversation. This command always requests a public reply, even if a
reader linked a library. Select **My access & prices** to check your
own library privately. The original card stays the same for everyone.

Recommendations show up to five books together. Private catalog search shows
three cards per page. Use **Next** and **Previous** to page privately.
The bot reads the work IDs from the original menu without repeating
the search. Each card can include a cover, series and position, formats
and a short description. Choose **Details** beside a book or select one
from the menu. Every selection starts a separate private reply so a
slow lookup cannot replace a newer choice.

One detail view covers all known formats. The series and position
sit beside the cover with the author. Separate text blocks show
library access when requested, genres, formats, recording length,
narrators and a short synopsis. Expand **Full synopsis** for a
longer description and **Edition details** for the available publisher,
date, language and length by format. The catalog groups equivalent
series names when their positions agree and uses the library's genre
labels. It can fill gaps from editions matching the title and original
language. The catalog samples editions, so a missing format can mean
the bot hasn't seen it yet.

A linked library can return connected store prices on an exact audiobook
match. A confirmed holding replaces shopping links with a link to the
reader's book when the library supplies a public HTTPS page with sign-in.
Private library results carry short-lived selections bound to that
patron. The plugin checks them again on `detail`. Update both Bookclerk
and the Discord plugin for these features. Older libraries can still
return plain results.

Store buttons are grouped and labeled by format. If the reader doesn't
own the book, the Worker can check an audiobook ISBN and an ebook ISBN
in parallel in the US Apple storefront. Set the optional Actions secret
`GOOGLE_BOOKS_KEY` to also check ebooks with Google Books. Each quote
requires a match for that format. When a price is unavailable, the bot
can use the edition's own ASIN for Audible or Amazon, or offer an ISBN
search on Downpour for audio, Google Play for ebooks and ThriftBooks
for print and audio CDs. An ISBN with no format supports a ThriftBooks
search only. Check the store for availability. The links contain no
affiliate tags or reader identifiers.

The Worker fetches a bounded JPEG by numeric Open Library cover ID.
If the fetch times out or Discord refuses the upload, Discord can display
the public cover URL instead. A missing image leaves the controls usable.
If Discord rejects the Components V2 layout, the bot can retry with
plain text and controls at the same destination.

### Podcasts

Use `/podcasts` to search shows or choose `kind:episode` to search episodes.
Both searches go to the public podcast catalog, even with a linked
library. Discord can display artwork from approved hosts, including
TWiT's separate audio and video covers. The Worker never fetches the
images.

Open a show for its directory links and indexed episodes. If it has no
indexed episodes and has an Apple Podcasts ID, the deployed bot can
request the ten most recent episodes on demand. It sends only that
public show number and fixed lookup parameters to `itunes.apple.com`.
Selecting an episode from this list checks the directory again. This
doesn't add episodes to catalog searches. The bot never reads the
publisher's feed or downloads transcripts.

## Book search

Try `/book` with a title, author, series name or description. Pasted
ISBNs, ASINs and catalog work or edition IDs use identifier lookup.
`/series` accepts a series name or a book such as `Golden Son`. It can
follow a ranked search with one metered series field query. Up to five
books appear together with their own covers, format labels, excerpts
and **Details** buttons. **Next** and **Previous** open a private page.
The menu lists up to 25 distinct books, with unknown positions last.
If membership is uncertain, the best general book match appears instead.

To browse privately, choose **Link your library** in `/help`, then
**Private search**. Automatic search uses the linked paired library
or your default. Without a link it uses the global catalog. You can
also choose **Global catalog** or require a library. A pending link
blocks automatic fallback. A failed library search stays out of the
catalog. Changing links invalidates pending searches and personal
recommendations on the old link. Check `/libraries` before trying again.
The previous `/search` interaction is still understood privately during
the command rollout.

Global searches and recommendations share limits. A cold search may
take up to 18.5 seconds. The bot allows 19 seconds in total for routing,
limits and reads after deferring. If optional details or taste scores are
late, the bot can still show the recommended titles and authors.

### Recommendations from a catalog query

`/recommend query` accepts titles, authors, identifiers, field filters
and descriptions. The bot sends the original text to unified search
with a separate recommendation option. Only the catalog expands a few
complete phrases such as `snarky space travel`, `funny sci-fi` and
`cult classic sci-fi` for semantic retrieval. Qualified requests and
unfamiliar wording keep their meaning. For recognized requests the bot
checks up to eight candidates against titles, genres and descriptions.
Evidence of a cult following outranks a broad genre match. Film guides
rank below relevant novels. Club preferences still apply.

For a strong match to a title like `Red Rising`, the bot can make one
additional search for books by the same author. An exact top score and
a clear author credit are required. A series prefix also needs a second
top result by that author. The bot checks the credit on each candidate,
favors the requested work and sequels in reading order, and skips repeat
editions and boxed sets. It uses the catalog's series names and positions
to keep names containing commas intact. Only older records without those
fields use the combined label.

The usual limits apply. The extra search can use
up to ten seconds of the original 19 seconds, leaving at least five for
metadata. If fewer than three seconds are available for that search,
the bot keeps the original candidates without a second charge.

For catalog recommendations the bot puts distinct titles first. To keep
different notebooks with the same slogan from filling a club's list, it
holds back groups of three or more distinct titles with the same final six
words. A known series, audiobook or description exempts a book from that
check. The bot draws on the remaining candidates in score order if needed.
These adjustments apply only to recommendations from the global catalog.

## Book clubs

These commands work in any server the bot was added to. Nobody has to link a
library, and the server needs no pairing.

| Command | Who | What it does |
| --- | --- | --- |
| `/nominate` | Everyone | Puts a book on the server's list. Suggests books of the global catalog while typing; an ISBN or ASIN works too, and so does a title with its author |
| `/nominations` | Everyone | Shows the list |
| `/recommend` with a query | Everyone | Suggests up to five books from the global catalog, taking the club's past choices and members' tastes into account. Choose **Nominate…**, select a book and submit it to the club. Opening **Details** is private |
| `/withdraw` | Everyone | Takes back one's own book. Someone who manages the server can take off any |
| `/picks` | Everyone | Shows what the server picked before |
| `/taste` | Everyone, anywhere | Chooses whether one's taste may help clubs choose; on unless turned off |
| `/vote` | Manage Server | Closes nominations and posts a Discord poll for 1 to 32 days, 3 by default |
| `/pick` | Manage Server | Shows how the poll stands, then announces the book that is chosen and opens nominations again |
| `/clearclub` | Manage Server | Deletes the list and the past picks |

A list holds 25 books, at most 3 from one person. A poll holds 10, so with
more on the list `/vote` asks which ones to use. The others wait for the next
round.

The catalog is reached through the `CATALOG` binding, so the
`bookclerk-catalog` Worker has to exist before the bot is deployed. When the
catalog doesn't answer, nothing is suggested, `/recommend` finds no books,
and books are nominated by title and author.

## Develop

```sh
npm ci
npm run typecheck
npm run lint
npm test            # Vitest in the Workers runtime, fuzzing included
npm run coverage    # the same, with V8 coverage under coverage/
```

The tests run a stand-in for Discord and a stand-in for a library over a
real WebSocket. They reach no other host.

## Replay catalog search

Run the `discord-deploy` workflow manually with the **replay** input to
test a reviewed revision through a temporary Wrangler remote session.
The only service binding is `bookclerk-catalog#CatalogBooks`. No Discord
credentials, real users, routing data or WebSockets are involved. The
preview signs fixed synthetic interactions and replaces the entire Discord
transport with local mailboxes. The deployment job is skipped.

Select **podcast_replay** to include real show and episode reads after
deploying the catalog methods and paired metadata. This also disables
deployment. The gate checks selection IDs and rejects an unrelated detail
lookup even when the search succeeded. With podcasts enabled the replay
has 90 cases, including 13 public cases in each of five rounds, 21
single-run controls and four podcast checks.

The runner sends only fixed case names to Wrangler on loopback. A random
run credential expires in 15 minutes. Five rounds cover global title,
author, series, theme, recommendation, nomination autocomplete, ISBN, ASIN
and explicit global scope. Run with the public work fields enabled for
the author filter, quoted series and author exclusion checks. Both theme
cases require semantic retrieval.

A related-title control checks that `red rising` returns five Pierce Brown
books in order. Only the fixed second query for the same author and the
exact public work IDs selected from both responses can reach the catalog.

The `/book` check expects just the strongest match for `The Hobbit`
and its private access button. The `/series` check resolves `Golden Son`
and checks five separate cards for Red Rising in reading order.

Three more controls run `snarky space travel`, `funny sci-fi` and
`cult classic sci-fi` once each.
They check semantic retrieval, a five-book menu and five visible
**Details** buttons, with a cover, format and excerpt on at least one
card. They check for relevant results near the top and reject known
false matches such as notebooks. Only the replay checks specific titles
and authors. Separate cases exercise linked and unavailable libraries,
private field expressions, pending and failed lookups, timeouts and
invalid signatures.

An empty ISBN or ASIN response is reported under `misses`. The public
Open Library seed returned *The Hobbit* for ISBN `9780261102217` and
*The Fourth House* for ASIN `B009GG3Q82`. Both must match. The same
seed lacked `B08G9PRS1K`, so an informative miss is expected there.
Separate synthetic identifier controls check the rendering path.
The exclusion replay requires results for `author:herbert -author:frank`.
The cards must show a matching author and every returned credit is checked
for the excluded name, including those beyond the display limit. The
catalog discovery replay covers title restrictions with excluded authors.
A match can be through an alternate title or edition.
When ranked search reports `not_loaded`, `notLoaded` counts those replies,
`titlesOnly` counts labeled fallbacks and `unavailable` counts rendered
error messages. These still fail the ranked search check. `blocked` counts
attempts to send an unexpected request across the service boundary.
`semantic` counts ranked replies that used the query vector. `late`
counts acknowledgements taking at least two seconds, including timeouts.

The log reports aggregate counts and first, p50, p95 and p99 timings in
milliseconds. `ackMs` and `totalMs` measure elapsed time in the Worker,
`catalogMs` covers service calls, and `firstLineMs` and `wallMs` include
the development proxy. The proxy can buffer the first line. These figures
exclude Discord delivery, production D1, rate limits and library round trips.

## Deploy

[`discord-deploy.yml`](../../.github/workflows/discord-deploy.yml) deploys on
a push to `main` that changes `tools/discord/`, and on demand from `main`.
Without any of the settings below it posts a notice and deploys nothing.

### Settings

1. The repository secrets `CLOUDFLARE_API_TOKEN` and
   `CLOUDFLARE_ACCOUNT_ID`, shared with the other Worker deploys. The token
   must be allowed to deploy `bookclerk-discord`, add its custom domain and
   edit D1 (see
   [API token permissions](../../docs/contributing/automation.md#api-token-permissions)).
   A new Worker has to be
   [created first](../../docs/contributing/automation.md#first-deploy-of-a-new-worker).
2. The organization variable `DOMAIN`. The Worker is served at
   `discord.<DOMAIN>`, the address the Discord plugin dials.
3. Three repository secrets from the application's pages in
   [Discord's developer portal](https://discord.com/developers/applications):

   | Secret | In the portal |
   | --- | --- |
   | `DISCORD_BOT_ID` | General Information, Application ID |
   | `DISCORD_BOT_KEY` | General Information, Public Key |
   | `DISCORD_BOT_TOKEN` | Bot, Token |

> [!IMPORTANT]
> Discord's developer terms forbid embedding an application's credentials
> in an open source project. Keep all three out of the repository, also the
> id and the public key.

### What a deploy does

1. It asks Discord which application the token belongs to, and stops when
   the id or the public key is another one's.
2. It deploys the Worker with its route and the three secrets. The first
   deploy creates the D1 database.
3. It applies `migrations/`.
4. It waits until `/v1/interactions` refuses an unsigned request.
5. Adding the bot to a server asks for View Channel, Send Messages, Embed
   Links, Attach Files, Create Polls and Read Message History. The bot uses
   Attach Files for global catalog covers. If Discord refuses an upload, the
   bot retries without the covers and keeps the controls. Pairing still works.
   `/pick` uses Read Message History to read the votes. Adding the bot to a
   person's own account asks only for its commands. Then it registers `COMMANDS`
   (`commands.ts`), replacing the ones Discord has. Someone who added the bot
   to their own account gets all but the ones for pairing and for a club's
   list, which need the bot in the server.
6. It gives Discord the address. Discord calls it with good and bad
   signatures before it accepts it, and from then on the bot answers people.

### By hand, in the developer portal

These have no setting in Discord's API:

1. Read Discord's developer terms and developer policy.
2. Under **General Information**, set the privacy policy URL to
   `https://<DOMAIN>/privacy#discord`. The terms ask it of every
   application, so set it before anyone else uses the bot.
3. Terms of service for the bot's users have to be written before the bot is
   submitted for verification.

### After the first deploy with book clubs

Try a whole round in a test server. Discord's documentation exempts a bot's
own messages from the Message Content intent, which should let `/pick` read
the votes of its poll. If it doesn't, `/pick` says it has no votes to count.

### Turn it off

Turning off **Public Bot** in the portal stops new servers from adding it.
To stop the bot at once, do all three:

1. Disable the `discord-deploy.yml` workflow, or the next deploy undoes the
   steps below.
2. Clear the interactions endpoint URL in the portal. The commands stop
   working; the bot can still post new books in paired channels.
3. Reset the bot's token in the portal. The posts stop; on its own this
   leaves the commands working.
