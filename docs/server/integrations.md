# Integrations

This page connects Bookclerk to other apps, such as Audiobookshelf and Discord. It
also covers Bookclerk acting as the sign-in provider for those apps, and
signing in to Bookclerk with another provider.

## How integrations work

An **integration** is an outbound plugin. It can:

- react to library events, such as a finished acquire;
- report its health through probes;
- take part in the **Accounts** and claim-ticket flow, which links people
  to their identity in another app (used to personalize Discover).

There is no plugin `kind = "integration"`. An integration plugin exports
`remoteLibrary`, declares `[[events.consumers]]`, or both, and may
declare `oidc` and `cli`. A metadata provider (`metadata`), a media
downloader (`mediaDownload`), a metadata file reader (`metadataFiles`), a
notifier (`notifier`) and a model plugin (`ai`) also show in the
integration family. See [Plugins](../plugins/README.md).

Third-party integrations install as external plugins; see
[Turning on a third-party integration](#turning-on-a-third-party-integration).

## Commands

| Task | Command |
| --- | --- |
| Show each integration's health | `bookclerk integrations status` |
| Run the probes | `bookclerk integrations test` |
| Probe one integration | `bookclerk integrations test --integration audiobookshelf` |
| Ask it to scan | `bookclerk integrations scan --integration audiobookshelf [--force]` |
| Make a claim ticket | `bookclerk integrations tickets create --provider audiobookshelf --external-user-id <id> [--label "Display name"]` |
| List claim tickets | `bookclerk integrations tickets list` |

These commands go through the `IntegrationRegistry` capabilities. Each
plugin keeps its own HTTP client inside its package.

## Audiobookshelf

The first-party integration is **Audiobookshelf**. It is a TypeScript
plugin that runs in `workerd`, in
`crates/bookclerk-plugins/optional/integration-audiobookshelf/`.

The plugin does Audiobookshelf work only: scans, listening sync, sign-in
with Audiobookshelf credentials, and watching users through `pollEvents`.
Claim tickets and the Accounts page are part of Bookclerk itself; the host
polls `pollEvents`, mints each user's claim ticket, and then acknowledges
the users it minted (`ackEvents`) so the plugin stops reporting them.

### Set it up

The integration is a plugin instance, with its settings in the database.
It runs on a host when its deployment there is `present`.

| Setting | Default | Notes |
| --- | --- | --- |
| `base_url` | none | Required: the Audiobookshelf address. `https://`, or `http://` on a loopback address only |
| `api_key` | none | A secret, sealed in `encrypted_secrets` |
| `library_id` | none | Optional |
| `watch_users` | `true` | Watch Audiobookshelf users for claim tickets |
| `notify_scan_on_acquire` | `true` | Ask Audiobookshelf to scan after an acquire |
| `allow_credential_login` | `true` | Let people sign back in with Audiobookshelf credentials |

1. Approve the plugin in **Settings → Plugins**. It asks to reach any
   public website, because it can't know your server's address in
   advance. It only ever calls the `base_url` you set.
2. If your server is on a private or loopback address (your home
   network, a Docker network, or the same machine), add it to the
   plugin's consent: its host name or IP address as a fetch host, and
   its address range as a CIDR (for example `192.168.1.20/32`). You can
   also take "Any public website" out and keep only your server. See
   [Capabilities and consent](../plugins/capabilities.md).
3. Set the address:

   ```sh
   bookclerk plugins config set audiobookshelf base_url https://abs.example.com
   ```

4. Enter the API key (read from stdin):

   ```sh
   bookclerk plugins config set audiobookshelf api_key --secret
   ```

5. Deploy it:

   ```sh
   bookclerk plugins deploy audiobookshelf
   ```

> [!NOTE]
> Plain `http://` is refused except on a loopback address, so the API key
> and sign-in passwords never cross a network unencrypted. Put a server
> on your network behind HTTPS.

The one setting that stays in `config.toml` is the public address, used
as the sign-in issuer and in shareable invite links:

```toml
[integrations]
# public_origin = "https://bookclerk.example.com"
```

### What it does

- Reports health through `integrations status` and `integrations test`.
- On `book_acquired`, asks Audiobookshelf to scan the library
  `library_id` names, when `notify_scan_on_acquire` is on. A scan request
  that fails is retried. It asks again on `book_acquire_reset`, so a book
  whose files are gone leaves Audiobookshelf too.
- Can watch Audiobookshelf users with `pollEvents`, so the host can mint
  claim tickets. See [Watching users](#watching-users).
- Lets people sign back in with Audiobookshelf credentials
  (`oidc.authenticateUser`), when allowed.
- Can sync listening progress (`supports_listening_sync`) into the shared
  `listening_progress` table. Discover uses it when it is there.
- Hands over the listening sessions the server keeps, for the
  [stats](stats.md). See [Listening history](#listening-history).
- Reads and writes Audiobookshelf's sidecar files for a book: its
  `metadata.json`, the plain-text `.nfo`, `desc.txt` and `reader.txt`
  (the `metadataFiles` entrypoint). Bookclerk hands it one file at a
  time and checks every answer; these calls need no network access. The
  [plugin README](../../crates/bookclerk-plugins/optional/integration-audiobookshelf/README.md#sidecar-files)
  lists what each format carries.

> [!NOTE]
> Bookclerk does not look for sidecar files yet. The metadata file sync
> work will start using the plugin to read and write them on storage.

### Watching users

With `watch_users` on, the host asks the plugin for new Audiobookshelf
users on a schedule and mints a claim ticket for each one:

1. The first time the plugin starts, it records the users the server
   already has. Those users never get a ticket.
2. On each poll, the plugin lists the server's users and reports the ones
   it has not reported before.
3. The host polls every 5 minutes while the plugin sleeps between calls,
   or every 30 seconds when it stays running.

The plugin also listens to Audiobookshelf's live updates, so a new user
usually gets a ticket within seconds instead of at the next poll:

1. When it starts, and on each poll, the plugin opens Audiobookshelf's
   Socket.io channel if it is closed, signing in with the API key. The
   host holds the connection while the plugin sleeps and answers the
   server's keep-alive pings itself.
2. Each other message wakes the plugin. When Audiobookshelf announces a
   new user (`user_added`), the plugin asks the host to poll now.
3. If the channel closes (the server restarts or refuses the key), the
   next poll opens it again. Polling keeps working the whole time.

The live channel needs the `sockets` permission; without it the plugin
only polls.

The plugin keeps the users it has reported in its `LISTENING_STATE`
database, as a hash of each user id. So a user created while the plugin
slept is still reported by the next poll.

Each reported user also stays pending until the host acknowledges it.
The host acknowledges a user only after its claim ticket is minted, so a
poll reply lost on its way to the host, or a ticket that could not be
minted, is answered again by the next poll. The plugin records an
acknowledged user as known before it clears the pending entry; if that
write fails, the user stays pending rather than being reported as new.

> [!NOTE]
> Without the `LISTENING_STATE` database grant, the plugin cannot keep
> that list across a sleep, so it stays running and remembers reported
> users in memory. A daemon restart then records the server's users
> again, and a user created while the daemon was down gets no ticket.

### Listening sync

Listening sync is a registry capability, open to any integration:

```sh
bookclerk discover sync-listening
```

The API equivalent is `POST /api/discover/sync-listening`. Every enabled
integration that offers listening sync contributes. Ranking reads only the
shared table and never calls a plugin's client.

Each item is matched by its identifiers, never by its title:

1. Its ASIN is tried first, then its ISBN, against the library's edition
   identifiers. Owned books, catalog entries and wishes all record theirs
   there.
2. When the editions carrying that identifier belong to one work, the item
   is stored against that work, and against the edition too when exactly
   one edition carries it.

An item that names no work (no identifier, or one the library does not
know, or one shared by two works) is not stored: a stored row always
points at a work, so its title and authors are read from the work rather
than copied onto the row. A sync is written in a few bulk reads and
atomic batches sized to the database plugin's limits.

The Audiobookshelf plugin remembers what each person's progress looked
like when it last sent it, in its own `LISTENING_STATE` database:

- A sync sends only the progress that changed since the last one, and
  skips looking up the Audiobookshelf items whose progress did not move.
- Once a day it sends each person's whole progress again. That picks up an
  item the library did not know yet, or a person linked since.
- It forgets a person who has not been synced for seven days.
- Until you approve that database in the plugin's consent, every sync
  sends all progress, as before.
- One sync makes at most about 1,000 requests to Audiobookshelf. On a
  large server a sync can stop there, and the next one goes on from that
  point, so everybody has their turn after enough syncs. This needs the
  database: until you approve it, every sync starts again from the first
  person.

### Listening history

The same command also reads the listening sessions an integration keeps,
into the hours the [stats](stats.md) count. The Audiobookshelf plugin does
this; a plugin that keeps no sessions is not asked again.

- A session is stored when its listener is linked to a patron and its
  ASIN or ISBN names a book in the library. Others are passed over.
- Bookclerk remembers how far it read, so a sync reads only what is new
  or changed. It reads the whole history again when somebody is linked,
  and once a week, to pick up what it passed over.
- A session read again replaces what was stored, so nothing counts twice.
- One sync reads at most 200 pages of 200 sessions. The next goes on from
  there.
- The Audiobookshelf API key must belong to an admin user, because only
  admins may list everybody's sessions.

API coverage notes:
[`crates/bookclerk-plugins/optional/integration-audiobookshelf/openapi/PIN.md`](../../crates/bookclerk-plugins/optional/integration-audiobookshelf/openapi/PIN.md).

## Discord

> [!IMPORTANT]
> `/book`, `/series`, `/recommend`, `/podcasts`, `/nominations` and
> `/picks` share the lookup with everyone in the conversation by
> default. Add `private:true` to show the result only to you.
> This includes recommendations from your own library.

Use `/book query:Dune` to see one match from your linked library.
Without a link, the bot searches the global catalog. Use
`/book query:Dune scope:global` to search the catalog even when
linked. Try a title, author, series, ISBN or ASIN. Choose
**Check pricing** for a private reply about your access and store prices.

Try `/series` with a series name or a book such as `Golden Son`. The
bot shows one series with up to five books in reading order. Choose
**Next** for a private page, or pick any book from the menu for
private details. Ask for `Red Rising Trilogy` to see just the trilogy.
If no series can be confirmed, the bot shows the best matching book
instead.

Try `/recommend query:funny sci-fi`, `/recommend query:author:herbert`
or `/recommend query:Red Rising`. The bot shows up to five catalog
books together. For a strong title match, it looks for other books by
that author and favors sequels in reading order. With a query, you can
use this command without linking a library. With no query, it shares
up to five picks from your linked library. Use `/recommend private:true`
to see those picks privately.

> [!NOTE]
> A result can appear in a server channel even when you installed the
> bot just for yourself. Discord can keep the reply private if the
> server hasn't installed the bot and you lack
> [Use External Apps](https://docs.discord.com/developers/topics/permissions).
> Selecting a recommendation opens its details privately.

Use `/podcasts` to find shows, or choose **Episodes** to search episodes.
The audio and video versions of a show such as *Security Now* can have
different covers. Open a show to browse its episodes ten at a time.
Pick one from the menu for details and longer notes. Show and episode
details open privately.

If a show has no indexed episodes, Bookclerk checks its listed public
feed for recent episodes. The same check can supply missing artwork
and descriptions. Bookclerk saves the public details in the background.
If the feed has no usable episodes, the bot can ask Apple Podcasts for
up to ten using the public show number. These additional episodes
appear on the show page until the search index catches up.

The starter guide in `/help` and the invitation from `/addbot` are
shared. Help topics, account settings and setup commands open privately.
Submitting a search form from the guide shares the results. For a
private lookup, use the slash command with `private:true`.

The Discord plugin connects your library to the Bookclerk bot. Patrons can
search the library and see their recommendations in Discord, and a server can
hear of new books. It is a TypeScript plugin that runs in `workerd`, in
`crates/bookclerk-plugins/optional/integration-discord/`.

| Setting | Default | Notes |
| --- | --- | --- |
| `library_name` | `Bookclerk library` | What people on Discord see your library called, at most 80 characters |
| `post_new_books` | `false` | Post books added to the library in every connected server |

### Turn it on

1. Approve the plugin in **Settings → Plugins**. Three permissions are optional.
   The bot needs access to library recommendations to show each patron
   their picks. Taste match access lets the bot show personal matches,
   check ownership and use club members' taste to suggest books.

   To enable **Add to wishlist**, grant both taste match access
   (`discover.matches:read`) and wishlist write access
   (`activity.wishlist:write`). Review both permissions after upgrading.
   The plugin connects out to `discord.bookclerk.app`, so your library
   needs no public address.
2. Give your library a name people will recognize:

   ```sh
   bookclerk plugins config set discord library_name "Maple Street"
   ```

3. Deploy it:

   ```sh
   bookclerk plugins deploy discord
   ```

### Link a patron

Each patron links their own Discord account:

1. In Bookclerk, open **Settings → Devices and apps → Connected services**
   and choose **Get a code** beside Discord.
2. In Discord, type `/link` and the code to the bot, in a server or in a
   direct message.
3. Check that the bot names the right library, and confirm.

Use `/book query:Dune scope:library private:true` to look only in your
library and keep the result private. The `scope` option chooses where
to look. The `private` option chooses who sees the result. The bot
answers commands and ignores plain messages.

Link each library you use. Check `/libraries` and use `/default` to
choose one. A server's paired library takes precedence if you linked
it. If a link is pending, a library is offline or it finds no match,
the bot keeps the search out of the global catalog.

Choose **Details** beside a book or pick one from the menu. Each card
shows the series, position, formats and a short description when known.
One page brings together the available formats, narrators and recording
length. Expand **Full synopsis** to read more or **Edition details** for
publisher, date, language and length when available.

Shared library cards show the book information without your library
name, ownership status, personal prices or library links. The titles
can still reveal what interests you. When someone chooses
**Check pricing** on a shared library card, the bot looks up the displayed
title in the public catalog and checks that the title and author match.
Each reader gets a short private answer with the title, availability
and relevant links. Only private replies show prices. Use
`/book private:true` to see the full book description and pricing
together. Opening **Details** from a list also gives the full view.

Only you see how the book matches your taste, whether your library has
it and any personal prices or samples. When your library knows your
match, both private views can show a percentage and a chart comparing
up to six of your interests with the book. If you own it and your
library provides a public HTTPS link, choose **Open in my library**.
If the library has the book but no public address, open Bookclerk and
search for the title. For a book you don't have, an exact audiobook match
can include your connected store prices. Choose **Open in Discover** to
see the recording on your library's website when it has a public address
and a matching store listing. The private reply links to the lowest-priced
stores for each format and currency, including ties.

On public catalog cards, choose **Check pricing** for a private quote.
For audiobooks the bot looks for a Downpour download. For print it
compares new copies in stock on ThriftBooks across the editions it
can verify. An exact price can change and excludes shipping and tax.
Buttons labeled **Search** open a store search without promising stock
or a particular price.

Choose **Add to wishlist** on either private view to save an unowned
book with a matching ASIN or ISBN. Discord confirms the save privately.
Repeated taps leave one entry. No purchase is made. The wishlist follows
your library's usual visibility and sync settings. If the button expires
after 15 minutes, check pricing again.

In a server that installed the bot, your taste can also help its
[book club](#run-a-book-club) choose. `/taste` turns that off. To end a
link, choose **Remove** in Bookclerk or type `/unlink` in Discord.

`/addbot` gives anyone a button that adds the bot to a server they manage, or
to their own account, where it works in every conversation.

### Connect a server

Bookclerk sets **Manage Server** as the default permission for `/pair`,
`/unpair`, `/vote`, `/pick` and `/clearclub`. Server administrators can
change who may use each command in Discord's integration settings.

1. Open the plugin's page under **Settings → Plugins** and choose **Get a
   code** under **Connect to this library**.
2. In the server's channel for new books, type `/pair` and the code.
   Confirm the library name. The bot itself needs **View
   Channel**, **Send Messages** and **Embed Links** in that channel. A library
   can have up to 10 servers.
3. To have new books posted there, turn on `post_new_books`:

   ```sh
   bookclerk plugins config set discord post_new_books true
   ```

Allow **Attach Files** for the bot to upload global catalog covers.
This permission is optional. If Discord refuses an upload, the bot can
use the public Open Library cover link. The book details and controls
still work without a cover.

New books are posted together every 15 minutes, up to 10 with their cover,
author, narrator and length, and the rest as a number. Everyone in the
channel sees them, also the books you hide from some patrons, so think about
who is in it. A post names no patron.

### Run a book club

Install the bot on the server to use nominations, voting and club
preferences. Nobody has to link a library and the server needs no pairing.
The channel sees successful nominations and withdrawals, polls and
winners. Empty lists, refusals, selection menus and preliminary counts
stay private.

1. Members type `/nominate` and choose a book from the suggestions. For a book
   that is not suggested they give its title and author. `/nominations`
   shares the list. Use `/nominations private:true` to check it privately.
   Only the person who nominated a book can use `/withdraw` to take it
   back before it enters a poll. One person can have up to 3 books on
   the list. For ideas, try `/recommend query:cozy mystery`.
   Choose **Nominate…**, select one of up to five books
   and submit the form to add it to the club's list.
2. A member with access to `/vote` starts the vote. Nominations close
   and the bot posts a Discord poll. It needs **Create Polls** in that channel.
3. A member with access to `/pick` checks the poll and announces the
   next read. Nominations then open again. `/picks` shares earlier
   reads. Use `/picks private:true` to see them privately.

`/recommend` with a query puts books first that resemble what the club
nominated and read, and that its members would like. For the second, the bot
asks the libraries of members who linked one and use the bot in that server.
A library answers only likely, neutral, unlikely or unknown for each book. The
bot uses it when at least three members have an opinion, and never says whose
it was. Each member can turn it off for themselves with `/taste`.

The bot gives different titles a turn before repeating a title. It also
holds back groups of near-identical titles, such as notebooks printed with
the same slogan, when it has other books to suggest.

`/clearclub` deletes the list and the earlier reads.

### What the bot sees

Searches, answers and posts pass through the bot, which the Bookclerk project
runs. It keeps which Discord accounts and servers belong to which library,
and the library's name. It does not keep or log what is searched, answered or
posted. For a book club it keeps the server's list and its earlier reads, and
who nominated each book until that book is in a vote. It also keeps in which
servers people with a linked library last used it, for 90 days, unless they
turned `/taste` off. What a library says about someone's taste is used for the
one answer and not kept. `/forget` deletes what it keeps
about you. This leaves messages already sent through Discord in place.
See [the privacy notice](https://bookclerk.app/privacy#discord) and
[Sharing catalog results in Discord](../adr/discord-catalog-results.md).

## Open Library, Audnexus and Hardcover

Three optional **metadata providers** ship as plugins: `openlibrary`
(book records from [Open Library](https://openlibrary.org)), `audnexus`
(audiobook records, chapter layouts and author biographies from [Audnexus](https://audnex.us))
and `hardcover` (book, ebook and audiobook records from
[Hardcover](https://hardcover.app)). They describe what those catalogs say
about a book; they never change your library on their own.

| Plugin | Answers | Reaches |
| --- | --- | --- |
| `openlibrary` | Lookups by Open Library edition id, work id or ISBN; searches by title and author | `openlibrary.org` |
| `audnexus` | Lookups and chapter layouts by ASIN; authors' biographies and pictures by Audible author id | `api.audnex.us` |
| `hardcover` | Lookups by ISBN or ASIN; searches by title and author; a book's other editions | `api.hardcover.app`, `link.bookclerk.app` |

Bookclerk asks every deployed metadata provider, in turn, when it:

- matches held editions without an ASIN to an Audible ASIN
  (`library.enrich_from_audible`), looking each Audible catalog
  candidate up by ASIN (see
  [Matching to Audible's catalog](stores.md#matching-to-audibles-catalog));
- fills in title details in Discover;
- overlays an Audible chapter layout, cover and tags onto plain audio
  during acquire;
- fills gaps (subjects, description, cover, language) on owned books: the
  books of an upload when it is done, and the whole library after a scan
  and once a day, about 25 books a minute. `bookclerk discover
  enrich-metadata` and `discover recommend` do up to 25 books at once;
  the record's ids for the work are kept too, and when another book in the
  library already has one of them, the two become one book with both
  recordings (see [One book, several recordings](#one-book-several-recordings));
- reads the biographies and pictures on the pages of authors and narrators
  (`audnexus`, [`wikipedia`](#wikipedia) and [`catalog`](#bookclerk-catalog)).

None of this needs a store account. A library made only of uploads and drop
folders uses its providers just the same.

With no provider deployed, ASIN matching, the acquire overlay and gap
filling find nothing and leave your library as it is; Bookclerk has no
built-in lookups to fall back to, and skips the Audible catalog searches
ASIN matching would otherwise make. Discover title details still fill what
they can from the Libro.fm catalog when a deployed `libro` source finds the
book's ISBN. A provider that fails, or gives no answer within 30 seconds, is
logged and skipped, and the next one is asked. A provider that asks to be
called less often is not called again for the wait it names (a minute when
it names none, an hour at most), and counts as failed until then.

The acquire overlay asks the providers deployed on the node that runs the
download, so an acquire is routed to a node that runs a provider with the
guest up, alongside the acquire's `local` outputs, whenever one does. When
none does (the provider is down, or deployed only on other nodes than the
outputs), the acquire still runs, without the overlay. The preference also
lapses for an acquire that waits in the queue past the requirements grace
period, so a node without the provider may then run it. In a library, deploy
providers on the nodes that hold your `local` outputs.

These plugins are optional, so they aren't installed by default. Install
the plugin first, as [Installing plugins](plugins.md#installing-plugins)
describes; approving and deploying act only on an installed plugin.

To turn one on:

1. Approve its network access:

   ```sh
   bookclerk plugins approve openlibrary --yes
   ```

2. For Open Library, set a contact address. Open Library asks API users to
   identify themselves, so it can reach you before it limits heavy use:

   ```sh
   bookclerk plugins config set openlibrary contact_email you@example.com
   ```

3. For Hardcover, link a Hardcover account and pick it as the lookup
   account. Hardcover's API answers only signed-in requests, and each one
   runs as a Hardcover account:
   1. Deploy the plugin (step 4), then open **Accounts** and connect
      **Hardcover**. The page that opens leads to hardcover.app through
      Bookclerk's sign-in relay, `link.bookclerk.app`. When you have
      approved, the relay shows a short code: go back to your library's
      page and type it there. Give the code to nobody, since whoever has it
      could link your Hardcover account to their own library (see the
      [ADR](../adr/sign-ins-finish-where-they-started.md)). This works for
      a branch that is not reachable from the internet too.
   2. In the plugin's settings, set **Lookup account** to that account
      (only accounts an administrator connected are offered; members'
      own Hardcover accounts stay theirs), or
      from the CLI (the id is the one **Accounts** shows):

      ```sh
      bookclerk plugins config set hardcover lookup_account <account-id>
      ```

   Bookclerk keeps the account signed in, and spends at most 40% of the
   account's daily Hardcover allowance on lookups; past that, lookups wait
   until midnight UTC. Without a lookup account the plugin still starts,
   and every lookup fails as unauthorized.

4. Deploy it:

   ```sh
   bookclerk plugins deploy openlibrary
   ```

Each call makes at most one request to Open Library or Hardcover, or one
per ASIN (up to five) to Audnexus. Their health checks make no request at
all. Hardcover limits how many requests each token makes; when it asks
Bookclerk to slow down, the call fails as rate limited and is tried again
later.

> [!NOTE]
> Hardcover's API terms forbid using its data to train large language
> models that are published or used commercially.

### One book, several recordings

A translation is a book of its own in the store that sells it, and two
stores may give one book different titles. When a provider's record for one
of your books names a work your library already has under another title, the
two become one book: its page lists both recordings, and the address of the
one that went away opens it.

The global catalog knows which work a translation was made from when
Wikidata states it. The catalog plugin passes that on, so the two become one
book here. Only a few translations are linked that way so far.

Only an id decides this, never a title. Two books stay separate when:

- no author is on both;
- an Administrator has split them;
- one person has a shelf, a rating, a review or an open wish on both.

A split puts them back: it moves the recordings you choose to a book of
their own, and the two are not joined again.

### Hardcover shelves

A patron who connects their own Hardcover account on **Accounts** keeps
their reading in step with it through [store sync](stores.md#store-sync):
the shelf (want to read, currently reading, read, did not finish), the
rating in half stars, the review, and the days they started and finished
a book. Hardcover holds no books for the account, so Bookclerk finds each
of the patron's own books on Hardcover by its Hardcover, ISBN and ASIN
identifiers and remembers the Hardcover book it matched. A book Hardcover
cannot match is left alone. The patron's *Want to read* shelf and
[their wishlist](stores.md#want-to-read-books-on-the-wishlist) are kept the
same, both ways; books on
the other shelves that are not in the library do not come in. Connecting the account turns
on its scan, which is what starts each sync; a scan of a Hardcover
account lists no books. An account linked before shelf sync existed
lacks the permission to read and change shelves: its sync fails as
signed out until the patron connects it again on **Accounts**.

The patron does not have to move a book by hand. A minute of listening
puts it on *Currently reading* with its start day, and finishing puts it on
*Read* with its finish day, on Hardcover as in Bookclerk
([the rules](playback.md#rules-worth-knowing)). Listening in another
store's app counts as well, once that store's sync brings the new place
in.

Hardcover keeps a rating, review and dates only for a book on a shelf,
and no review headline. So a finished book with no shelf goes on *Read*,
a rating for a book on no shelf stays in Bookclerk, taking a book off
every shelf there drops its rating, review and dates on Hardcover (they
are sent again when it is shelved), and the review goes without its
headline. Two books in the library that Hardcover sees as one book sync
only the first. A change to one book syncs to the patron's Hardcover
account straight away, even before its first full sync. When Hardcover
asks a sync to slow down, Bookclerk waits as long as it asks (at most two
minutes at a time, a few times over) and carries on, so a large library
syncs at Hardcover's pace rather than failing part way.

## Wikipedia

The optional `wikipedia` metadata provider reads plot summaries for
Discover, and biographies and pictures of authors and narrators.

### Plot summaries

Discover gets each book's
plot summary, from the plot section of its Wikipedia article. A store's
blurb sells a book; a summary says what happens in it, so books whose
blurbs read alike are told apart. It finds the article through
Wikidata, by the book's ISBNs and Open Library ids, never by its title,
in the languages of your books and of your embedding model, then
English. It answers nothing for a book Wikidata does not link to an
article with a plot section.

Bookclerk embeds the summary with your text embedding model and keeps
the vector and the summary, with the article's title, address, revision
and licence, which must be shown wherever the summary is. Summaries are read only on a node that serves a text
embedding model, and asked again every 30 days. Wikipedia text is
licensed [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).

### Biographies and pictures

An author's or narrator's page shows the introduction of their Wikipedia
article and their picture from
[Wikimedia Commons](https://commons.wikimedia.org), when no store has
one. The plugin finds the person through Wikidata: by an id a store or
catalog gave them, or through one of their books. It finds a narrator by
name only when Wikidata knows one narrator or actor of that name, and
shows nothing when it cannot tell people apart. The page names the
source, the licence and, for a picture, who made it. People are asked
about again every 30 days; the plugin sends Wikimedia their names and a
few of their books' identifiers, and nothing about your patrons.

### Turning it on

| Plugin | Answers | Reaches |
| --- | --- | --- |
| `wikipedia` | Plot summaries by ISBN or Open Library id; biographies and pictures of authors and narrators | `www.wikidata.org`, `query.wikidata.org`, `*.wikipedia.org`, `commons.wikimedia.org` |

Pictures come from `upload.wikimedia.org` through the
[`media_download` plugin](#cover-images-and-samples), like every cover.

The plugin makes one request at a time, half a second apart, and waits
when Wikimedia asks it to slow down. Wikimedia asks API users to name
themselves, so set a contact address:

```sh
bookclerk plugins approve wikipedia --yes
bookclerk plugins config set wikipedia contact_email you@example.com
bookclerk plugins deploy wikipedia
```

## Bookclerk catalog

The optional `catalog` metadata provider looks books and people up in
Bookclerk's own shared catalog, which joins Open Library's records with
Wikidata's facts and Wikipedia's texts. One plugin then answers what
otherwise takes three.

For a deliberate global search, run this command with the plugin enabled.

```sh
bookclerk plugins catalog search --query "a mystery aboard a spaceship" --limit 10
```

This command sends the text you type to `api.bookclerk.app`. It returns ranked
JSON with work ids, titles, authors, scores and a `meaning` flag indicating
whether the service used semantic search. Ask for 1 to 50 works. Automatic
metadata lookups never use this command or send your library's search text.
The command uses its own short-lived sign-in so the service never receives
public queries and background prefixes under the same key.

| Plugin | Answers | Reaches |
| --- | --- | --- |
| `catalog` | Lookups by ISBN, ASIN, Open Library, Hardcover or LibriVox id, or any other source's own id of an edition or work; the audio editions of a book in a bestseller list; searches by title and author; English plot summaries; English biographies of authors | `api.bookclerk.app` |

It is built so that looking a book up does not tell the catalog which
book it is:

- It sends only the first 20 bits of a hash of the identifier or title. The
  catalog answers with every book whose hash starts that way, about a
  hundred, and the plugin picks yours on your machine.
- What a book links to (its work, its authors) is read together with the
  links of at least three of those neighbours, so the steps after the
  first one do not give the book away either.
- It signs in with a key it makes for the occasion and forgets, so one
  session's lookups are not tied to the next one's. A session lasts an
  hour at most and ends when the idle plugin goes to sleep. There is no
  account and nothing to set up, and it works in a library without a store
  account too.

Most store identifiers of audiobooks are not in Open Library. The catalog
learns them as [libraries contribute](#what-the-plugin-contributes), so at
first expect it to know few books by ASIN and more by their print or
ebook ISBN. A book without an ISBN is searched by its title and author
instead, and what is found only fills in missing details: it never decides
that two books are the same. A book found by one of its identifiers also
gets the catalog's own number for it, so two stores' copies of one book can
be recognised by it.

For the books in a store's or a newspaper's bestseller list, Bookclerk asks
every provider that places print editions (this one and Open Library) which
audiobooks each book has, and adds their answers together, along with the
audiobooks Hardcover lists for it. Those lists are
public, so many books are asked for in one request.

What the catalog can still see is your server's IP address, when it
asked, and which group of books each request was about. It keeps none of
these; a service that did, and compared many requests, could work out
some of the books. The plugin sends no titles, no names and nothing about your
patrons.

Signing in takes about a second of processor time, which keeps one
machine from posing as thousands. The catalog allows 30 requests a
minute and a lookup takes about four, so the plugin spaces its requests:
filling in a large library goes at about seven books a minute.
Plot summaries and biographies are Wikipedia's, licensed
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/), and are
shown with the article they come from.

### What the plugin contributes

Unless you turn it off, the plugin also sends the catalog two things:

- **What your stores say about their editions.** Public sources know little
  about audiobooks, and your stores know who reads them and how long they
  are. For each book that one of your store accounts holds, the plugin sends
  the store's title, authors, narrators, series, publisher, date, length,
  language and whether it is abridged, with the store's own number or ISBN
  and the name of the store's plugin. It sends nothing for a store plugin
  you installed from a folder or a registry of your own. The catalog shows a
  fact only after two libraries have sent the same.
- **The [audio fingerprints](media.md#audio-fingerprints) of your
  audiobooks**, so that libraries can recognise the same recording under
  different stores and numbers. A fingerprint recognises a recording and
  can't be played. It is sent only for books your library downloaded from a
  store that sells it under an ISBN or ASIN, with that number and the
  length of each file.

You approve the two apart, and either works without the other.

- It never sends uploads, files, names of people here, accounts, prices or
  what anyone has listened to.
- It signs what it sends with a key your library makes for this alone. The
  catalog can tell that two contributions came from the same library, not
  whose it is, and lookups never use that key.
- It works in the background once an hour, for five minutes at most, and
  goes through the library once a day. The first time through a large
  library takes days.

To look books up without contributing:

```sh
bookclerk plugins config set catalog contribute false
```

To become a new contributor, forget the key with
`bookclerk plugins config unset catalog signing_key` and restart the plugin.

Once the service is open:

```sh
bookclerk plugins approve catalog --yes
bookclerk plugins deploy catalog
```

## Cover images and samples

The `media_download` plugin downloads cover art and storefronts'
audio samples for Bookclerk. It ships with every install and is on by
default, so there is nothing to set up. Bookclerk never fetches a cover or
sample URL from a store or catalog itself; it asks a deployed media
downloader, which streams each body back to the host. Bookclerk treats every body as
untrusted: it checks the real file type, decodes it with size limits and
re-encodes it before storing or playing it.

Cover art and samples live on each store's and catalog's own servers, so
this plugin asks for **any public website** (`*`) rather than a list of hosts. That
grant never reaches IP addresses, `localhost`, or private, loopback or
cloud-metadata addresses, even through a public name that resolves to
one.

A plugin can't use that grant to reach a website you didn't approve.
Bookclerk keeps a cover, picture or sample address only when its host is
one the plugin that named it may reach, or one listed under
`media_host:` in that plugin's approval. It drops any other address and
logs a warning; the title itself is kept. If a plugin's covers stop
appearing after an update, look for a permission waiting for approval in
**Settings**. See
[Covers and samples on other hosts](../plugins/capabilities.md#covers-and-samples-on-other-hosts).

As a [platform plugin](../plugins/capabilities.md#platform-guests) it
gets that access without asking. To stop a node from downloading covers
and samples, turn the plugin off there; titles then show placeholder
covers and offer no samples:

```sh
bookclerk plugins undeploy media_download
```

`bookclerk plugins deploy media_download` turns it back on.

Each call fetches at most 32 URLs, four at a time, each capped in size
and time: 10 MiB and 15 seconds for an image, 32 MiB and 60 seconds for
an audio sample. Its health check makes no request.

### Where a title's cover comes from

A scan stores the cover address the store lists for each title, so a new
library shows covers before any book is downloaded. Audible, Libro.fm,
Chirp and GraphicAudio's web library list one. GraphicAudio's device
sign-in lists none, so those titles wait for a catalog match, metadata or a
download. A library scanned before scans carried covers gets them on the
next full scan of each account.

Showing any store cover needs a deployed media downloader. Without one, a
cover request answers `503` and the page keeps its placeholder.

### How covers are served

Library titles, Discover, catalog search, title details, the wishlist and
the request queue give each cover two fields: `cover_url`, the remote address the
store or catalog named, and `cover_path`, a same-origin path such as
`/api/covers/<token>`. Add the longest side you want in
pixels to the path: `/128`, `/240`, `/360`, `/540`, `/720`, `/1080` or
`/full`. A cover is never enlarged, so a size larger than the original
answers with the original. The web app measures each cover on the page and
asks for the smallest size that covers its pixels, high-density screens
included.

The first request for a cover:

1. checks the token. It carries the remote URL and a signature only this
   node can make, so the route never fetches a URL the API didn't hand
   out;
2. downloads the image through the first deployed media downloader;
3. re-encodes it in the confined media worker, as the full image and the
   size asked for (see [Cover images](media.md#cover-images));
4. stores both under `cache/covers/` in the files directory, unless the image host sent `Cache-Control: no-store`. Then the cover is
   served but not kept, and the next request downloads it again.

The first request for another size makes that size from the stored full
image, without a new download, and stores it beside the others. A size no
page asks for is never made. While the media worker can't run, the full
image answers instead.

Later requests are served from that cache, with a one-year `immutable`
cache header and an `ETag`, so a browser that checks anyway gets
`304 Not Modified`. Search results, Discover and each page of the library list
download their first 24 covers in the background, so a page usually waits only for its own size to be made.
Discover starts as soon as a feed is stored, before any page asks for it,
so a first page load doesn't wait on every cover's download and re-encode
at once.

The web app warms the browser's copy too. A few seconds after sign-in,
once the covers on the first page have loaded, it reads what the Library
(its first 40 rows), Wishlist and Accounts pages show first. It then loads
their thumbnails and store icons in the background, at the sizes those
pages use, two at a time and always after any cover still loading on
screen. Opening one of those pages then shows its images from the
browser's cache. On the hosted demo this happens while the visitor is on
Discover. Library rows show this cached thumbnail first and fall back to
the full-size cover saved beside an acquired file only when the thumbnail
can't load.

The library list asks for a cover only when its row or tile is on screen or within
one screen above or below it, and loads its next rows at the same distance.
A cover still loading when its row moves further away is cancelled, so
scrolling fast through a long library loads the covers where you stop. A
cover that failed is asked for again when its row comes back near the
screen.

Each cover a request downloads logs a DEBUG line, `cover fetched and
processed`, with `wait_ms` (waiting for another request's download of the
same cover), `fetch_ms` (the download), `process_ms` (the media worker,
including its queue) and `write_ms` (writing it to the cover cache). That way a slow cover response in a diagnostics
report shows where its time went. A size made later from the stored image
logs `cover size made from the cached image` with its `process_ms`. A background batch logs `cover prefetch
batch done` with its counts and times.

At most two of these batches download at once, and a cover already in
one batch isn't downloaded again by another.

A cover that fails isn't retried for 10 minutes. A cover path always
names the same image, so a cached cover is never downloaded again. How
much the cache keeps is under [Cache retention](#cache-retention).

Next to the entries, `cache/covers/index.journal` records when each image
was downloaded, how long it stays fresh, the image host's `ETag` and
`Last-Modified`, and when it was last served. Bookclerk reads it when it
starts and never serves it. If it is lost, Bookclerk rebuilds it from the
entries on disk; every image other than a cover is then downloaded again
the next time it is shown.

The acquire overlay gets its cover the same way, so Bookclerk itself
never requests a cover URL. Without a deployed media downloader, covers
answer `503` and the overlay keeps the store's own cover.

The web app loads covers only through `cover_path`, so a browser never
contacts the store's or catalog's image host. It shows a placeholder until
a cover arrives, loads covers as they scroll into view, and cancels a
download when its cover leaves the page. A cover that fails to load is
tried again after about 5 seconds, then 10, 20 and 40 (each wait varies by
up to a quarter, so covers that failed together don't all retry at once),
each time only once it is on screen; failure answers are never cached, so a busy server or a
cancelled download does not leave the placeholder for good.

### Other images

The same service serves every other image the web app shows from
somewhere else, as a 128 px JPEG:

- **Store icons** at `GET /api/stores/{id}/icon`, the icon a deployed
  storefront or integration names for its sign-in button. Accounts,
  Settings and plugin consent show plugin logos through a signed path
  (below).
- **Gravatars** at `GET /api/avatars/gravatar/{hash}`, where `hash` is a
  user's `gravatar_hash`. An address with no Gravatar answers `404`, and
  the web app shows a monogram.
- **Sign-in provider pictures** through the `picture_path` next to each
  `picture_url` (`/api/auth/me`, `/api/users` and wishers), a signed
  `/api/images/<token>` path. Remote plugin logos use the same kind of
  path.

These answer with a shorter browser cache header instead of `immutable`,
because the image behind the address can change: the browser uses its
copy for an hour, then keeps showing it for up to a day while it checks
with Bookclerk, which answers `304 Not Modified` when nothing changed.

Bookclerk checks its own copy with the image host in the same way. The
host's `Cache-Control`, `Expires`, `Date` and `Age` headers say how long
the copy stays fresh, kept between one hour and seven days, and 24 hours
when the host says nothing. Once that time is up:

1. Bookclerk keeps serving the cached copy, so nobody waits.
2. In the background, it asks the image host again, sending the stored
   `ETag` and `Last-Modified` as `If-None-Match` and `If-Modified-Since`.
3. A `304 Not Modified` starts a new freshness period, and a new image
   replaces the old one. If the request fails, the old copy stays and
   isn't checked again for 10 minutes.

So a changed picture shows up within about a week at most, and usually
much sooner. When the image host answers `404 Not Found` or `410 Gone`
for an image Bookclerk has not cached, the route answers `404`, and the
miss is remembered for 10 minutes like any other failure. Other download
failures answer `502`. An image the host sends with `no-store` is served but never
kept. Without a deployed media downloader they answer
`503` and the web app shows a monogram. Gravatars are downloaded at most
four at a time, since anyone signed in can name a new hash; a request
over that limit also answers `503`.

### Cache retention

Covers and other images share one cache per node, under `cache/covers/`
in the files directory. Three limits keep it from filling the disk:

- **Budget.** The cache holds at most 1 GiB by default. When a new image
  takes it over, the images served least recently go until it is back
  at 90%.
- **Unviewed age.** An image nobody has been shown for 90 days goes, even
  under budget.
- **Free-disk floor.** When the disk holding the cache has less than 5% of
  its size free, or less than 2 GiB on a disk over 40 GiB, the cache
  shrinks to half its budget. Until the disk has room again, new images
  are served but not kept.

Each node checks these limits with its heartbeat (every 30 seconds). When
they changed, a new image took the cache over its budget or found the disk
low, or an hour has passed since the last sweep, the node queues a
`cache_sweep` job that only it can run; a sweep already queued counts, and
one already running is followed by another. The job sweeps the cache,
then deletes the download scratch folders under `cache/acquire`,
`cache/acquire-pdf`, `cache/convert` and `cache/chapter-align` that no running job owns and in
which nothing has changed for an hour. Last, it fingerprints up to 32
cached covers that were cached before Bookclerk recorded each cover's
fingerprint (see [Cover fingerprints](../adr/cover-fingerprints.md)). It
shows in the job list like any
other job. If the queue is full, or the job has waited five minutes behind
busy workers, the node sweeps the cache without it.

A swept image is first moved into `cache/covers/.trash/`, then deleted, so
a request never reads half an image; anything left there is deleted on the
next sweep or start.

`bookclerk nodes` shows what each node's cache holds, its budget and when
it was last swept:

```text
node-7f3a9c (this node) live target=- labels=-
  shared branch, owner -
  cpu 8.0 cores (budget 6.4, reserved 1.6, busy 0.4) | memory …
  cache 700M of 1.0G, swept 12 min ago
```

The budget and the age are library settings in the `core.cache` document
(see [Configuration](configuration.md#image-cache)), and a node can
override the budget:

```sh
bookclerk config set cache.budget_bytes 2147483648   # 2 GiB on every node
bookclerk config set cache.unviewed_days 30
bookclerk nodes set --cache-budget 268435456         # 256 MiB on this node
bookclerk nodes set --library-cache-budget           # back to the library's
```

## Metadata files

The `metadata_files` plugin reads and writes the metadata files that tools
without a plugin of their own keep next to a book's audio. It ships with
every install and is on by default. It handles:

- **OPF** (`*.opf`, such as Calibre's `metadata.opf`): title,
  description, publisher, date, language, genres, ISBN and ASIN,
  contributors by role, and one series. Bookclerk can write it: a change
  rewrites only the elements of the fields it sets and leaves the rest of
  the file as it was.
- **Kodi `album.nfo`**: title, description, publisher, date, genres and
  authors, as Kodi and Jellyfin read them. Bookclerk can write it the same
  way.
- **CUE sheets** (`*.cue`): title, date, genres, authors and the track
  list as chapters. Bookclerk can update a sheet that exists. The plugin
  can also create a sheet from the book's audio files, placing each
  chapter in the file it starts in, but only once Bookclerk passes it
  those files, which it does not do yet. When a book has several files,
  Bookclerk writes their chapters but does not read them back from the
  sheet.
- **Libation's catalog record** (`<book name>.metadata.json`): the
  Audible product Libation saves at download. It is read-only, because it
  is the store's record rather than the library's.

Formats that belong to a tool with its own plugin, such as
Audiobookshelf's `metadata.json`, live in that tool's plugin (see
[What it does](#what-it-does)).

It has no network or file access. Bookclerk hands it one file at a time
and checks every answer, so a damaged or hostile file can at most be
reported as unreadable.

> [!NOTE]
> Bookclerk does not look for these files yet. The plugin is on and ready,
> and the metadata file sync work will start using it to read files on
> storage. Until then it changes nothing in your library.

To turn it off on a node:

```sh
bookclerk plugins undeploy metadata_files
```

## Claim tickets and Accounts

A **claim ticket** links a person to their identity in another app. With
`bookclerkd` running and an integration configured:

1. The operator makes a ticket with `integrations tickets create`.
2. The person opens the ticket link. A shareable `https://…/?ticket=`
   link needs `integrations.public_origin`.
3. The ticket is redeemed (`POST /api/portal/redeem`) into a session
   (`bookclerk_portal_session`, `Path=/`) tied to that identity.
4. On later visits, the person can sign in with the integration's
   credentials (`POST /api/portal/login/integration`), if
   `allow_credential_login` is on.
5. They manage their store accounts on **Accounts**
   (`/api/portal/sources`, `/api/portal/connections` and others).

Repeated failures on the redeem and login routes are answered `429` with
`Retry-After`, like
[other sign-ins](sign-in.md#too-many-failed-sign-ins). When the app behind
an integration can't be reached, the attempt does not count, the answer is
`503` with a general message, and the detail goes to the log.

Linking accounts and redeeming tickets happen in the web app, on
**Accounts** and the sign-in page. The portal API is `/api/portal/*`.

> [!IMPORTANT]
> Keep the daemon's listen address trusted. The control plane itself
> needs the operator's authentication; claim tickets are only how people
> claim an identity.

## Bookclerk as the sign-in provider

Bookclerk can be an OpenID Connect authorization server, so
Audiobookshelf (or another app) signs people in with their Bookclerk
user, never with the shared operator token.

Discovery document: `GET /.well-known/openid-configuration`.

| Endpoint | Notes |
| --- | --- |
| `/oidc/authorize` | Authorization code with PKCE (`S256`). Needs a user's session; the operator Bearer is refused |
| `/oidc/token` | `authorization_code` and `refresh_token`. Errors are RFC 6749 JSON (`{"error": "invalid_grant", "error_description": "…"}`) |
| `/oidc/userinfo` | Takes a Bearer access token |
| `/oidc/jwks` | The public key that checks the tokens' signatures, as a JSON Web Key Set |
| `/oidc/revoke` | Revokes a refresh token, and with it every later token of the same sign-in |

With operator auth off (`[daemon.auth] enabled = false`) the provider is off
too: everyone who can reach Bookclerk is the operator then, so it cannot vouch
for anyone to another app.

### Register an app

Add each app as an OIDC client in **Settings → Signing in → Apps that sign
in with Bookclerk**,
or with `GET`/`POST`/`PUT`/`DELETE /api/auth/oidc/clients`. Changing
clients needs the operator: an Owner elevates first, since a client can
sign people in elsewhere. Without elevation an Owner sees them read-only.

- Every client has an **Enabled** switch. A disabled client can't
  authorize.
- A client can turn off refresh tokens and limit its scopes to `openid`,
  `profile` and `email`.
- You define custom clients yourself.

### The Audiobookshelf client

When the Audiobookshelf plugin is installed, Bookclerk adds an
`audiobookshelf` public PKCE client. It starts **disabled** until you turn
it on.

- It comes from the plugin's `oidcClients` call, or from
  `[[oidc.clients]]` in `plugin.toml` when the plugin isn't loaded.
- Its redirect URIs are read-only. They are built from the plugin's
  `base_url` plus Audiobookshelf's callback path,
  `/auth/openid/callback`, not from Bookclerk's own port.
- Saving another `base_url` keeps the client on. If a plugin update changes
  the callback path, or the setting the address comes from, Bookclerk turns the client off, and you turn it on
  again after you check the new redirect URIs. The same happens when the
  client gets its first redirect URI after you turned it on, so set
  `base_url` first.
- Only the plugin that first declared a client ID keeps it. Another plugin
  that declares the same one is skipped, with a warning in the log. When two
  plugins declare a client ID nobody has yet, neither gets it.

### Point Audiobookshelf at Bookclerk

Set Audiobookshelf's OpenID issuer to:

- `integrations.public_origin`, when you set one; or
- the loopback address you open Bookclerk at, such as
  `http://localhost:8787` under the tray or `cargo dev`.

> [!WARNING]
> Off loopback, set `integrations.public_origin`. Bookclerk never uses
> the request's `Host` or `X-Forwarded-*` headers as the issuer.

> [!NOTE]
> Audiobookshelf's web UI is on port **13378**. Bookclerk stays on
> `daemon.listen` (**8787** by default) and never binds 13378.

### Tokens

**Refresh tokens** last 30 days and work once: each use returns a new one.

- Using a replaced token again ends that sign-in, new token included,
  because the app and somebody else must both hold its tokens. The person
  signs in to the app again. The security audit log records it as
  `oidc_refresh_token_reused`.
- An app must therefore store the new token before it uses it, and must
  not refresh one sign-in from two places at once.
- Changing or resetting the person's password, disabling them, or signing
  them out everywhere ends all their apps' sign-ins. Ending one browser
  session, by signing out or from **Devices and apps**, ends the ones
  approved in it. A browser session that only expires ends nothing.
- Deleting an app's client ends every sign-in to that app.
- An app that is still signing in when one of these happens cannot finish:
  its one-time code stops working, and the person signs in again.
- An access token already issued keeps working until it expires.

Access and ID tokens are JWTs signed with RS256. The library has one
signing key of its own, made the first time it is needed and sealed in
`encrypted_secrets`. Apps check a signature with the public key from
`/oidc/jwks`; the token's `kid` header names it. The operator token plays no
part, so rotating it leaves the tokens valid.

> [!NOTE]
> An app set up by hand needs `RS256` as its signing algorithm and the
> `jwks_uri` from the discovery document. In Audiobookshelf, press
> **Auto-populate** beside the issuer to read both again.

Decision record:
[Plugin-provided OIDC clients](../adr/plugin-oidc-clients.md). Plugin
notes: `crates/bookclerk-plugins/optional/integration-audiobookshelf/`.

## Single sign-on from another provider

Bookclerk can also **use** one or more OIDC or OAuth providers for its own
sign-in, while staying the authorization server for Audiobookshelf.

- Signing in through a provider creates or links a Bookclerk user.
- Audiobookshelf still trusts Bookclerk's issuer; its `sub` is the
  Bookclerk `user_id`.
- The provider's tokens are never passed on.
- The operator is never an OAuth subject: never created, linked or shown
  on the SSO sign-in page.

### Configure providers

```toml
[auth.oidc]
enabled = true

[[auth.oidc.providers]]
id = "corp"
name = "Company SSO"
issuer = "https://idp.example.com/realms/corp"
client_id = "bookclerk"
provision = "mapped_role"
role_claim = "groups"
role_map = { "bookclerk-owners" = "owner", "bookclerk-admins" = "administrator", "bookclerk-users" = "member" }
link_by_email = false

[[auth.oidc.providers]]
id = "google"
name = "Google"
preset = "google"   # google | github | apple | discord
client_id = "....apps.googleusercontent.com"
provision = "allowlist"
default_role = "member"
allowed_email_domains = ["family.example"]
link_by_email = true
```

The operator can manage the same settings in **Settings → Signing in**, and an
Owner can once they turn on **Operator access**; without elevating, an
Owner sees them read-only. The page writes `[auth.oidc]` and
`integrations.public_origin` to `config.toml`, and keeps client secrets in
`encrypted_secrets` instead of TOML. Administrators can't see or change them.

### Client secrets

Give each provider's secret in one of these ways:

- the environment variable `BOOKCLERK_OIDC_<ID>_CLIENT_SECRET` (hyphens in
  the id become underscores);
- the sealed store, `encrypted_secrets` (`kind=oidc_client`,
  `name=<provider id>`);
- `client_secret` in TOML, which is redacted from logs.

**Sign in with Apple** also needs `apple_team_id`, `apple_key_id` and a
`.p8` private key (`BOOKCLERK_OIDC_<ID>_APPLE_PRIVATE_KEY`, or the sealed
store). Bookclerk uses them to mint the ES256 client-secret JWT, and
Apple's callback is a `POST` (`form_post`).

The redirect URI is `{effective origin}/api/auth/oidc/callback`. The
effective origin is `integrations.public_origin` when set, and otherwise
the bound loopback address (`localhost` under the tray or `cargo dev`).
A browser that opened Bookclerk at a loopback IP address, such as
`http://127.0.0.1:8787`, is sent back to that address, so register it with
the provider too. **Settings → Signing in** shows the one in use. Off loopback, set `public_origin`.

### Who gets in

| `provision` | Who gets in |
| --- | --- |
| `mapped_role` | Only people with a mapped group (`owner`, `administrator` or `member`). The default for company providers |
| `any` | Anyone the provider signs in, created as `default_role` (usually `member`). Suits social sign-in at home |
| `allowlist` | People who sign in **and** match the email, domain or `sub` allowlist |
| `invite_only` | Nobody new. SSO only links a user you created first (by `sub` or a unique email) |

- With `mapped_role`, the role syncs at every sign-in (Owner, then
  Administrator, then Member). Demoting the last Owner is blocked, though
  the sign-in still succeeds.
- With `any`, nobody becomes Owner or Administrator unless `role_map` also
  matches.
- Mapping a role to `operator` is rejected.

### Linking by email

A provider identity is keyed by `(provider id, sub)`, stored as
`portal_identities.provider = oidc:{id}`.

`link_by_email` attaches a new `sub` to the one active user with that
email, but only when the provider proves the email is **verified**:
`email_verified`, GitHub's `/user/emails`, Discord's `verified`, or
Apple's ID token.

> [!CAUTION]
> The social presets (Google, GitHub, Apple, Discord) turn
> `link_by_email` on by default in Settings. Custom providers default to
> off, so an unverified email from them can't attach to an existing
> Owner.

### Elevation and sign-out

- An Owner elevates with a provider step-up on a linked provider, a
  passkey or a local password. Bookclerk never stores a provider password.
- A step-up asks the provider for a fresh sign-in (`prompt=login` and
  `max_age=0`) and checks the answer: the ID token's `auth_time` must not
  be earlier than the request, give or take a minute for clocks that
  differ. Without a fresh `auth_time` the Owner is not elevated, and
  **Settings → Your account** says to use a passkey or a password.
- GitHub and Discord can't say when a person signed in, so they sign
  people in but never elevate.
- If a provider is down, passkeys are the way in for users. The operator
  token stays the host's break-glass.
- Logging out (`POST /api/auth/logout`) is local; it doesn't end the
  provider's session.

### Endpoints

| Endpoint | Notes |
| --- | --- |
| `GET /api/auth/oidc/providers` | Public list of sign-in buttons |
| `GET`/`PUT /api/auth/oidc/config` | Owner or operator lists, operator replaces providers (secrets redacted). `public_origin` pins the issuer; `detected_origin` is this request's origin, only when it is a bound loopback address |
| `GET`/`POST /api/auth/oidc/clients` | Owner or operator lists, operator creates clients of Bookclerk as provider (a confidential secret is returned once) |
| `PUT`/`DELETE /api/auth/oidc/clients/{id}` | Operator: update or delete a client |
| `POST /api/auth/oidc/clients/{id}/rotate-secret` | Operator: make a new confidential secret (returned once) |
| `GET /api/auth/oidc/login?provider=` | Start SSO (PKCE and nonce; Apple uses `response_mode=form_post`) |
| `GET /api/auth/oidc/elevate?provider=` | Owner step-up (`prompt=login`, `max_age=0`); needs a provider that reports `auth_time` |
| `GET`/`POST /api/auth/oidc/callback` | Token exchange, then create or link the user (Apple posts `form_post`) |
| `GET /api/auth/oidc/identities` | The current user's linked providers |
| `GET`/`POST`/`DELETE /api/auth/passkeys…` | Passkeys: register (optional `name`), sign in, elevate |
| `GET`/`PUT /api/auth/mfa-policy` | Owner or operator reads, operator changes: require TOTP or a passkey with a password |
| `POST /api/auth/totp/enroll/*`, `GET`/`DELETE /api/auth/totp`, `POST /api/auth/totp/login` | Authenticator-app TOTP |

See [ADR: first-party identity](../adr/first-party-identity.md) and
[Web app and sign-in](sign-in.md).

## Turning on a third-party integration

An external integration enrolls with an `absent` deployment.

1. Install it under `$BOOKCLERK_FILES_DIR/plugins/<name>/`.
2. Approve what it asks for:

   ```sh
   bookclerk plugins approve echo --yes
   ```

3. Deploy it:

   ```sh
   bookclerk plugins deploy echo
   ```

The Echo example walks through this in [Plugins](../plugins/README.md).

## Next steps

- [Web app and sign-in](sign-in.md): roles, passkeys and second factors.
- [Managing plugins](plugins.md): deploy, configure and approve plugins.
- [Security checklist](security.md): before the server goes public.
