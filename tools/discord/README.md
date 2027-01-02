# Discord bot

The `bookclerk-discord` Worker is the hosted half of Bookclerk's Discord
bot. Discord posts commands to it, and each library's Discord plugin holds a
WebSocket open to it, so a library needs no public address. The design is in
the [Discord bot ADR](../../docs/adr/discord-bot.md) and
[Sharing catalog results in Discord](../../docs/adr/discord-catalog-results.md).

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
| `taste-radar.ts`, `radar-font.ts` | Draw the private taste comparison in memory. Rebuild the glyphs with `node scripts/radar-font.ts` and Chromium |
| `tastes.ts` | How recommended books go with a club's members and with the person who asks |
| `catalog.ts` | Questions to the global catalog, and the limits on them |
| `commands.ts` | The slash commands as Discord takes them |
| `frames.ts` | The protocol with libraries, and the sans-IO parser for their messages |
| `library.ts` | The Durable Object that holds one library's sockets and waiting questions |
| `routing.ts`, `migrations/` | The D1 database: libraries, links, pairings, codes and book clubs |
| `render*.ts` | Help topics, book cards, detail views, store links and escaping |
| `discovery-layout.ts` | Components V2 lists, private detail panels and plain text fallbacks |
| `render-public.ts`, `series.ts` | One shared work or series and private follow-up actions |
| `price-key.ts` | Matching a shared title and author to a catalog work without a library handle |
| `podcasts.ts`, `podcast-cover.ts` | Show and episode results, detail controls and approved artwork |
| `apple-work.ts` | Match one public work credit to a recording when the catalog's ISBNs miss |
| `apple-episodes.ts` | Recent episodes and verified episode destinations for Apple Podcasts |
| `public-media.ts` | Bounded thumbnail attachments and public ISBN price lookups |
| `storefronts.ts` | Edition identifiers and destinations for each store and format |
| `discord.ts` | The calls to Discord's API |
| `scripts/setup.ts` | Verifies the app, registers commands and the Worker address, and updates the bot profile |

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
| `ask` | A `question` from a Discord `user`: `search`, `recommend`, `tastes`, `suits`, `detail`, `wish`, `link` or `pair` |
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
supersedes these offers. An unheld audiobook can carry a private
`discoverUrl` to the matched store product on the library's public web
app. Both questions wait in memory only.

On a known match the library can include one to six named `radar`
axes with the reader and book strengths scaled to 0–1000. The Worker
draws a private PNG in memory. The attachment description includes the
labels and values. An image failure leaves the score and controls usable.
Club ranking uses only the coarse words above.

An unheld edition can also carry a sealed `wishlistId`. Only a private
**Add to wishlist** click sends `wish` with that selection to the
current reader's linked library. The plugin checks the reader, expiry,
ownership and optional `activity.wishlist:write` permission again.
The library replies `done` if the book is now on the wishlist, including
when it was already there. No book title, selection or wishlist entry
is stored in the bot's pending request.

## Browse on Discord

Open `/help` and choose **Book**, **Series**, **Podcasts** or **Recommend**.
Submitting a search form shares the lookup. To keep it private, use the slash
command with `private:true`.

### Who sees each command in a server?

`/book`, `/series`, `/podcasts`, `/recommend`, `/nominations` and `/picks`
share the lookup by default. Add `private:true` to any of the six to
keep it between you and the bot. This applies even to personal picks.

| Command | What the channel sees by default | What only you see |
| --- | --- | --- |
| `/help`, `/addbot` | The starter guide or invite | Help topics and forms you open |
| `/book` | The query and one match from your linked library or the global catalog | **Check pricing** checks your own library and accounts |
| `/series` | One matching series with books in reading order, or the best matching book | Later pages and books opened from the cards or menu |
| `/podcasts` | The search and first results for shows or episodes | Show details, episode lists and episode details |
| `/recommend` | Your query and up to five suggestions from the catalog or your library, or library picks with no query | Details you open |
| `/nominate`, `/withdraw` | Accepted changes | Autocomplete, refusals and status checks |
| `/nominations`, `/picks` | The shortlist or previous picks | Empty-list notices |
| `/vote`, `/pick` | The poll and the announced winner | Selection menus and preliminary counts |
| `/pair`, `/unpair`, `/clearclub` | No setup messages | Codes, confirmations and results |
| `/link`, `/unlink`, `/libraries`, `/default`, `/taste`, `/forget` | Nothing | All account actions and replies |

A paired library's new arrivals are separate posts in its chosen channel.
A public command can be visible even if you installed the bot just for
your account. Discord can keep that reply private when the server hasn't installed
the bot and you lack [Use External Apps](https://docs.discord.com/developers/topics/permissions).
Only a server installation enables club preferences and nominations.
Use `/recommend private:true` without a query for private library
picks. A private lookup does not change who sees a subsequent nomination.

### Books

`/book` opens the strongest match immediately. Each recommendation
card can include a cover, series and position, formats and a short
description. Select a title from the menu or choose **Details** for a
private reply. The original list stays the same for everyone.

Public catalog cards can link to stores without displaying prices. Shared
library results include book metadata only. They omit the library name,
local selection handles, holdings, prices and library links. Sharing a
title or a set of personal suggestions can still reveal reading interests.

**Check pricing** opens a short private reply for the reader who presses
it. It names the book and shows ownership or the best available prices
and links. Both private views include your match score and a taste
chart when your library has enough information. The short reply
skips the synopsis and recording details.
Choose `/book private:true` for full details and pricing together. Opening
**Details** from a list also gives the full private view.
For a catalog work, the bot looks up its public ID. For a shared library
result, it searches the public catalog with a normalized prefix of the
displayed title. It checks the **full** normalized title and author credit
against the checksum on the control. A missing or mismatched credit
cannot produce an offer. The bot never uses another reader's library
selection to answer.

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
For an unheld recording, **Open in Discover** goes to that exact product
on the library's public site when the library can identify one. The
reader signs in there. The URL contains no sign-in token. The reply
lists eligible prices and links the lowest verified cash price for each
format and currency, including ties. It makes no exchange-rate or credit
conversion. A quote without a safe store URL is still visible.
Private library results carry short-lived selections bound to that
patron. The plugin checks them again on `detail`. For an unowned book
with a verified ASIN or ISBN, **Add to wishlist** saves it without
purchasing it. The Discord plugin needs both match access
(`discover.matches:read`) to check ownership and wishlist write access
(`activity.wishlist:write`) to save a book. Review both after upgrading. Update both Bookclerk
and the Discord plugin for these features. Older libraries can still
return plain results.

Full details group store buttons by format. Libro.fm comes first for a
verified, purchasable DRM-free download. Check up to three public audiobook
ISBNs against its signed-out catalog. Private replies prefer the lowest
known price per format and currency, breaking ties in favor of Libro.fm.
The US Apple storefront supplies direct ebook links and can also supply
private prices for ebooks and recordings. Check up to three compatible
ISBNs per digital format and keep the lowest verified US price. If
the recording ISBNs miss, the bot can ask Apple for a single unambiguous
audiobook matching the public catalog title and full author credit.
It never sends the reader's words or private library metadata to a store. Use the edition's own ASIN for Audible or Amazon. Filter Google
Books and Play destinations even in quotes from older linked libraries.
An ISBN with no format supports a ThriftBooks search only.

For public and private cards, Downpour lookups use up to three public
audio ISBNs with one shared timeout. Prefer the lowest priced download
to a disc. The product page can confirm a barcode. If that request
is throttled, use a unique audio result with a matching title and
author. The bot does not quote promotional prices from that search.
For print, follow one validated ThriftBooks work redirect and compare
its in-stock new offers against up to six catalog ISBNs. Prefer a
paperback on a price tie when the catalog identifies it. Link to the
exact item, including condition. These prices exclude shipping and tax
and can change. The bot checks a sample of editions and stores.
Links contain no affiliate tags or reader identifiers. The replay
disables all external product lookups.

The catalog prefers a matching edition and checks a compact work jacket
index in parallel. The Worker fetches a bounded JPEG by numeric Open
Library cover ID. On timeouts, connection failures, rate limits, temporary
server errors or refused uploads, Discord can display
the public cover URL instead. A missing image leaves the controls usable.
If Discord rejects the Components V2 layout, the bot can retry with
plain text and controls at the same destination.

### Podcasts

Use `/podcasts` to search shows or choose `kind:episode` to search episodes.
Both searches go to the public podcast catalog, even with a linked
library. The first three cards show artwork, credits and a summary.
Choose a result for a private panel. Open an episode from the show's
menu, expand long notes or return to the show. The bot edits the
reader's panel and leaves the shared results in place.

Indexed episodes take precedence. If a show has no indexed episodes,
the catalog can recover up to 32 complete recent entries from the
show's listed public feed. Browse ten per page. An episode uses its
own artwork or the show's cover. TWiT audio and video have distinct
covers. Missing credits, summaries and artwork can use the same read.

Only approved HTTPS feed hosts and paths qualify. The catalog checks
up to three visible shows or one on a detail page. Each read allows
256 KiB, 1.2 seconds and one redirect to another approved address.
It hands off the public show and episode data for ingestion without
making the reply wait for storage. A feed menu can refresh after
30 minutes, artwork after seven days and a miss after ten minutes.
The bot gives Discord validated image URLs, including supported RSS.com
and Podigee artwork. **Website** opens the publisher's show page, or an
episode page when available on a selected episode. Use the show website
when an episode has no separate page. Preserve the Apple Podcasts button.
For an episode, use a verified Apple track URL or compare the indexed ID
with Apple's episode GUID locally. To cover the older feed pages, a
selection can check up to 50 tracks for the same show within 384 KiB
and 1.8 seconds. A directory-only menu still needs just ten tracks.
When the GUID differs, require a single
match on show, full title, publication second and duration. A confirmed
episode number may prefix the feed title. If no track is confirmed,
label the available show link **Show on Apple Podcasts**.

**View show** can retry one temporary catalog failure within the original
deadline. Both reads count against the same limits. If navigation fails,
keep the current card and send a short private notice.

If both sources lack episodes, the bot can request up to ten recent
ones from Apple Podcasts. It sends only the public show number and
fixed lookup parameters to `itunes.apple.com`. Selecting an episode
from this list checks the directory again. Neither fallback extends
the episode search index. No transcript is downloaded.

## Book search

Try `/book` with a title or author. If you only remember the story,
describe who was involved, what went wrong and an unusual detail.
Both `/book` and `/recommend` accept up to 500 characters in commands
and multiline forms. Choose `scope:global` for a catalog plot search.
`/book` opens the strongest match and `/recommend` can show up to five
possibilities. Include `private:true` to keep the command private.
The linked library's search interface accepts 256 UTF-8 bytes.
The updated plugin forwards the longest complete prefix that fits.
For longer descriptions, choose the global scope explicitly.

By default the bot asks a linked
library, preferring the server's paired library if you linked it,
then your default library. Without a link it asks the global catalog.
Use `scope:library` to require a link or `scope:global` to go straight
to the catalog. Neither option changes the audience. For example,
`/book query:Dune scope:library private:true` keeps a library lookup private.

A pending link or a failed link check blocks automatic fallback.
A miss, refusal, timeout or offline library keeps the search out of
the global catalog. Changing links invalidates outstanding requests
on the old link. Check `/libraries` before trying again.

In the global catalog, ISBNs, ASINs and catalog work or edition IDs
use identifier lookup.
Use `scope:library` or `scope:global` with `/series` and `/recommend`.
Both default to the catalog for a query. Add `private:true` to either.
A library search stays on that library. It ranks its own holdings by
words and supplies at most ten matches. A series lookup may search again
by the confirmed series name. Up to five books appear on cards and the
selector lists the matches. With no query, `/recommend` asks for library
picks unless you chose `scope:global`, which needs a query.

A global `/series` accepts a series name or a book such as `Golden Son`. It can
follow a ranked search with one metered series field query. If the best
hit exactly matches a book title, the bot can read just its work record
to identify the parent series. When that record points to one distinct
series, even one named after that book, the bot loads editions together with its
siblings. A complete series posting that fits in a single result list
needs no extra ranked title lookup because the bot sorts those books by
position. Broad or incomplete postings still use ranking.
Ambiguous results use the full detail batch. The probe costs
one daily lookup. It reuses author names from search and allows up to
four seconds for a cold work record. Time beyond the first two seconds
comes only from the budget above eight seconds for the remaining reads.
For a confirmed member, a cold series lookup can use spare time beyond
the usual ten seconds while reserving five seconds for details. With
at least three but less than eight seconds left, the lookup can use
up to a third of that time.
If a numbered edition changes the series, the bot can make one
corrective field lookup under the same quota and deadline.

Asking for
a specific trilogy or tetralogy limits which volumes qualify. Conflicting
authors, boxed sets and duplicate positions are filtered out. Up to five
books appear together with their own covers, format labels, excerpts
and **Details** buttons. **Next** and **Previous** open a private page.
The menu lists up to 25 distinct books, with unknown positions last.
If membership is uncertain, the best general book match appears instead.

Global searches and recommendations share limits. A cold search may
take up to 18.5 seconds. The bot allows 19 seconds in total for routing,
limits and reads after deferring. If optional details or taste scores are
late, the bot can still show the recommended titles and authors.
Recommendations and the final list of a confirmed series allow up to
three seconds for works and seven seconds for editions. With less than 11 seconds left, the bot reserves one second
for the binding and shares the rest across both phases. An early work
response leaves more time for editions. The sample and overall deadline
stay the same.

### Recommendations from a catalog query

`/recommend query:funny sci-fi` is one example. The `query` option
accepts titles, authors, identifiers, field filters
and descriptions. In global scope the bot sends the original text to unified search
with a separate recommendation option. Only the catalog expands a few
complete phrases such as `snarky space travel`, `funny sci-fi`,
`cult classic sci-fi` and `martian space opera` for semantic retrieval.
Qualified requests and unfamiliar wording keep their meaning. For
recognized genres and settings the bot checks up to eight candidates
against titles, genres and descriptions. Evidence of a cult following
outranks a broad genre match. Film guides rank below relevant novels.
Catalog recognition and series position can break close ties.
For popularity requests, check up to 25 works for evidence of a
matching subject and, when requested, a bestseller listing. For
a remembered plot, compare up to 25 works and reward multiple
clues appearing together in a synopsis. Plot retrieval uses the
[global synopsis index](../catalog/README.md#search-by-plot). Club preferences still apply.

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
library, and the server needs no pairing. Discord enforces the server's
command permissions. The bot registers **Manage Server** as the default
for `/pair`, `/unpair`, `/vote`, `/pick` and `/clearclub`. Server administrators
can change those permissions in Discord. The bot does not repeat the
member role check on a command, button or menu.

| Command | Default access | What it does |
| --- | --- | --- |
| `/nominate` | Everyone | Puts a book on the server's list. Suggests books of the global catalog while typing; an ISBN or ASIN works too, and so does a title with its author |
| `/nominations` | Everyone | Shows the list |
| `/recommend` with a global query | Everyone | Suggests up to five books from the global catalog, taking the club's past choices and members' tastes into account. Choose **Nominate…**, select a book and submit it to the club. Opening **Details** is private |
| `/withdraw` | Everyone | Takes back only your own nomination, before it enters a poll |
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
catalog doesn't answer, catalog suggestions are unavailable. You can
still nominate books by title and author or request linked library picks.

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

## Check the Discord layouts

`gallery.test.ts` checks the bot's generated replies, privacy-sensitive
examples and coverage of registered commands. From `ui/`, run
`npm run test:discord` to check the same outputs visually. Add an example
when introducing a command, renderer or new layout. The [visual testing
guide](../../docs/contributing/ui/visual-testing.md#discord-replies)
explains how to record the synthetic examples without Discord or library
credentials. The gallery never contacts a store or a publisher.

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
has 94 cases, including 13 public catalog probes in each of five rounds, 24
single-run controls and five podcast checks. The Security Now audio
check requires a cover and episode menu with IDs for that show.

The runner sends only fixed case names to Wrangler on loopback. A random
run credential expires in 15 minutes. Five rounds cover global title,
author, series, description, recommendation, nomination autocomplete, ISBN, ASIN
and explicit global scope. Run with the public work fields enabled for
the author filter, quoted series and author exclusion checks. Both
description and recommendation cases require semantic retrieval.

A related-title control checks that `red rising` returns five Pierce Brown
books in order. Only the fixed second query for the same author and the
exact public work IDs selected from both responses can reach the catalog.

The `/book` check expects just the strongest match for `The Hobbit`
and its **Check pricing** button in the shared result. Other book
probes request `private:true`. The `/series` checks resolve `Golden Son`
and `Red Rising` and require five separate cards in reading order.
The name lookup also requires `Light Bringer` in the sixth menu slot. The
runner shows the completed call times in order for this fixed fixture.
Only the strongest work ID can be used for its initial metadata check.

The series and six single-run recommendation checks log only times
and counts for diagnosis. Compare `calls` with the length of
`completedMs` to spot unfinished or blocked reads. `details` and
`covers` count works and available covers before ranking. `complete`
and `relevant` count visible cards with the required facts and evidence
of the setting. Missing counts mean that stage did not produce a
validated result. These checks never log titles, queries or identities.

Five more controls run `snarky space travel`, `funny sci-fi`,
`cult classic sci-fi`, `space opera` and `martian space opera` once each.
Both space opera probes require five complete, distinct cards with
covers, credits, formats and excerpts, plus evidence of the setting.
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
   Attach Files for global catalog covers. If Discord refuses an upload,
   the bot can retry with public cover URLs and keep the controls.
   Pairing still works.
   `/pick` uses Read Message History to read the votes. Adding the bot to a
   person's own account asks only for its commands. Then it registers `COMMANDS`
   (`commands.ts`), replacing the ones Discord has. Someone who added the bot
   to their own account gets all but the ones for pairing and for a club's
   list, which need the bot in the server.
6. It gives Discord the address. Discord calls it with good and bad
   signatures before it accepts it, and from then on the bot answers people.

### Bot profile

During setup, update the application description if it is blank or matches
one of the previous stock descriptions. Keep custom wording and add the
project website if it fits. The first paragraph doubles as the short bio.

Once commands are registered, check the current bot ID. Only an explicit
empty banner allows a [profile update](https://docs.discord.com/developers/resources/user#modify-current-user).
Send the PNG alone and verify that Discord returns a banner hash for
that bot. Leave the avatar and any existing banner unchanged.

`profile/banner.html` adapts the website's social card for the avatar
overlap. Open it from the checkout in Chromium. Wait for the local Literata
font to load and capture the 1360 by 480 viewport at device scale 1 as
`profile/banner.png`. Check the lower left at both 300 by 105 and 400 by
140 before committing the source and image together.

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
