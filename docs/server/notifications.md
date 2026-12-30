# Notifications

Bookclerk can tell people when something happens: a sync that failed, a
book that arrived, a recommendation. The host decides who hears about
what; notifier plugins only deliver one finished message to one place.
The design is in the [notifications ADR](../adr/notifications.md).

> [!NOTE]
> Routing, the delivery log, the inbox, the web app's bell with browser
> and desktop notifications, the
> [settings pages](#in-the-web-app), the web API, the
> [webhook notifier](#the-webhook-notifier), the
> [Discord webhook notifier](#the-discord-webhook-notifier), the
> [email notifier](#the-email-notifier) and
> [account mail](#account-mail) (emailed invites, verified addresses and
> [password reset](#password-reset), with
> [recovery codes](sign-in.md#recovery-codes) in place of a lost second
> factor, and [recovery without a second factor](sign-in.md#recovery-without-a-second-factor)
> by administrator approval or after a waiting period) are built. The
> other chat, paging and push notifiers come later.

## How a notification travels

1. Something raises a notification: the host itself, or a plugin through
   its [`NOTIFY` binding](../plugins/abi.md#raising-notifications).
2. The host stores it, renders it once, and picks its destinations by the
   rules below. A patron notification also lands in that patron's inbox,
   and an operational one routed to **In app** lands in every active
   Owner's and Administrator's inbox.
3. Each destination gets a row in the delivery log and one `notify_send`
   job, which calls the notifier instance's `send`.
4. The notifier answers accepted, delivered, retry, or failed, and the log
   records it. A notifier whose service reports later what became of a
   message adds that to the log too (see
   [What the log can tell you](#what-the-log-can-tell-you)).

Every notification has a type, a severity (`info`, `warning` or
`critical`) and an audience:

| Audience | Who hears about it | Who decides where it goes |
| --- | --- | --- |
| `operational` | The people who run the library | Administrators, per type |
| `patron` | One patron | Administrators offer notifiers; each patron chooses |
| `account` | One person's sign-in mail | Not routed yet |

Host types have plain ids such as `test`. A plugin's types are named
`<plugin id>:<type id>`, so two plugins never collide. The host's own
types are:

| Type | Audience | Sent when |
| --- | --- | --- |
| `test` | `operational` | An administrator sends a channel the test notification |
| `library_books_arrived` | `patron` | A scan of a patron's own store account brought the library books it did not hold for that account; one notification per scan, with how many, also when the scan stopped part way |
| `follow_new_title` | `patron` | Bookclerk first learns of a title in a series or by a person the patron follows, after the follow's last check, with notifications on (see [Follows](../internals/discovery.md#follows)) |
| `job_failed` | `operational` | A job failed with no try left, such as a scan or a download (severity `warning`) |
| `store_sign_in_expired` | `operational` | A store scan failed with no try left because the store turned an account's saved sign-in down (severity `warning`) |
| `staff_alerts` | `patron` | The same two alerts, for an Administrator's or Owner's own address; never offered to Members |
| `library_new_books` | `operational` | Books arrived in the library, for a shared channel |
| `new_books` | `patron` | Books the patron may see arrived in the library, for the patron's own address |

Both alerts cover jobs that ran on a [branch](branches.md) too, and
`job_failed` covers a job no node could run. A branch on an older release
does not say that a sign-in was turned down, so its failed scan raises
`job_failed`.

`job_failed` and `store_sign_in_expired` may go to a channel many people
read, so they name the kind of work and the plugin, and link to
**Activity** or **Accounts** for the rest. They never carry an account, a
title or an error message. After one alert, later ones about the same kind
of work and plugin stay quiet for 24 hours, so a store that is down does not
fill the channel. A notification that could not be sent raises no alert;
the delivery log has it. While no route exists for a type, nothing is
stored for it.

### New books

New-book notices are off until an administrator turns them on, separately
for shared channels (a route for `library_new_books`) and for patrons (an
offer for `new_books`).

- Up to five books that arrive together get a notice each, with title and
  authors. A larger burst, such as an import, gets one notice that counts
  them and names the first ten.
- A book that was announced, on its own or in a burst's notice, is not
  announced again for 30 days, so a second copy or another edition raises
  nothing.
- A patron's notice names only books their
  [scope](../guide/sharing.md#limit-what-a-patron-sees) lets them see. A
  shared channel gets every book, so route it only where everyone may see
  the whole library.
- Podcast episodes are not announced.
- `new_books` and `staff_alerts` are raised only for patrons who have an
  address they go to. Those patrons also find them in their inbox; nobody
  else's inbox changes.
- `library_books_arrived` is separate and needs no setup: it tells the
  patrons a store account belongs to how many books its scan brought. A
  patron who also has `new_books` sent to an address gets both.

> [!NOTE]
> Another plugin, such as a chat bot, may post new books from the
> `book_acquired` event itself, and a channel that both serve then names each
> book twice. For now, turn new books on in only one of them for any one
> channel.

## In the web app

Two pages under **Settings** set everything below:

- **Library notifications**, for Owners and Administrators. **Channels**
  adds, renames, tests, resumes and removes channels. **What goes where**
  sends each kind of notification to channels and to the bell of Owners and
  Administrators, from a severity up. **What patrons may have sent** offers
  each kind through a plugin, to a role and those above it, on from the
  start or not. **Newest sends** lists the last sends to channels. What a
  patron had sent to their own address is not listed there.
- **Your notifications**, for each patron. **Where to send them** adds and
  removes the patron's own addresses, such as a Discord webhook. **What is
  sent** picks which address gets which kind. The page shows only what the
  patron's role is offered.

An address is never shown again once it is saved. To change one, remove it
and add it again.

The sections below name the web API routes the pages use.

## Channels and routes (administrators)

A **channel** is a library-wide destination: one notifier instance,
whose own settings say where messages go (a Slack webhook, a PagerDuty
service). Owners and Administrators manage channels under
`/api/notifications/channels`, and can rename, resume or delete
one.

A **route** sends one operational type to a channel, from a minimum
severity up. `PUT /api/notifications/routes/{type}` replaces a type's
routes; a type with no routes goes nowhere. An empty replacement also
clears a type the catalog no longer lists, or one a plugin upgrade moved
to the patron audience, so rules left from before can be removed (offers
work the same way). Offers for a type that is now operational make no
notifier eligible for patrons. `GET
/api/notifications/catalog` lists every known type and every notifier
instance, with the address fields each one asks patrons for.

**In app** is a built-in route target with the reserved destination id
`in-app`. It runs no plugin: an operational notification at or above its
minimum severity goes into the inbox of every active Owner and
Administrator, read when the notification is stored (a disabled account,
or someone who is no longer an Administrator, gets nothing). Route it like
a channel; `GET /api/notifications/routes` lists it first in its type's
routes.

To check a channel, `POST /api/notifications/channels/{id}/test` sends it
the host's `test` notification. A paused channel answers `409`: resume it
first.

## Offers and choices (patrons)

Administrators **offer** notifiers to patrons per patron type, with
`PUT /api/notifications/offers/{type}`. Only instances whose notifier
sends to personal addresses can be offered. Each offer says whether it is
on by default, and the lowest role it is open to in `min_role`: `member`
(everyone), `administrator` (Administrators and Owners) or `owner`. For
example, this offers new books to everyone, off until a patron picks an
address:

```json
{"offers": [{"plugin_instance_id": "…", "default_on": false, "min_role": "member"}]}
```

Left out, `min_role` is the lowest the type allows. That is `administrator`
for `staff_alerts`, and a lower role is refused with `400`; it is `member`
for every other type. The role that counts is the one the patron holds when
a notification is sent, so someone who is no longer an Administrator stops
getting what only Administrators may have, whatever they chose before. A
patron does not see offers their role is not open to. A disabled patron gets
nothing.

A patron adds their own address on a notifier offered for at least one
type with `POST /api/me/notifications/destinations`, and keeps at most 32
addresses. The address is a flat object
of strings, checked against the notifier's declared address fields and
then by the notifier itself, which may normalise it. The notifier must be
running to check it (`409` otherwise). The stored address is at most
1 KiB of JSON, and no more than the library database's cell limit once it is
sealed, or it is refused with `400`. Two requests racing for a patron's last free slot
cannot both take it, on any database.

An address may hold a secret: whoever has a webhook link can post with it.
So the library key seals each address before it is written, for that one
row, notifier instance and patron ([sealed values](../adr/sealed-values.md)),
and only a send opens it. No route answers it. Its secrets are scrubbed from
logs and from a plugin's error before the delivery log keeps it. When the key is missing or is
not the one that sealed the address, the send is dropped, the delivery log
says that the address could not be opened, and the address is not paused.
Library channels hold no address of their own: their plugin's settings do.

For each patron type, a patron's notifications go to:

- the destinations the patron chose with
  `PUT /api/me/notifications/choices/{type}`, each on a notifier offered
  for that type;
- nowhere but the inbox, when the patron turned the type off;
- otherwise, their addresses on the notifiers offered on by default.

A choice with no destinations (or `destination_ids` left out) sends
nothing outside the inbox, even with `enabled: true`.
`DELETE /api/me/notifications/choices/{type}` returns to the default. A
patron reads their settings with `GET /api/me/notifications`, and their
inbox with `GET /api/me/notifications/inbox`; `POST
/api/me/notifications/inbox/read` marks entries read. The inbox page's
unread total is read together with the page, so the two always agree.
Routing reads a patron's choice together with their addresses, so a
choice changed while a notification is routed applies whole, old or
new. An address turned off before the notification is stored gets no
copy: each delivery is written only while the choice still picks its
address, and when it no longer does, the new choice is followed instead.

### One-click unsubscribe

Each copy of a patron notification sent to a patron's own address
carries an unsubscribe link, so the patron can stop that kind of
notification at that address without signing in. Copies sent to
channels, account mail (invites, password resets, verification) and
libraries whose public origin is not set or is not `https` (RFC 8058
one-click needs HTTPS, so a loopback `http://` origin gets no link) carry
none. A copy also goes out without a link when the host cannot read the
library's master key (the link's signing key comes from it); the
notification is still sent. The email notifier puts the
link in the `List-Unsubscribe` header, which mail apps show as an
Unsubscribe button, and in the footer of both parts of the message.

The link is `https://<public origin>/unsubscribe/<token>`:

- Opening it (`GET`) shows a page with an **Unsubscribe** button and
  changes nothing, so a link scanner or preview that opens it turns
  nothing off.
- The button, or the mail app's own Unsubscribe button, sends `POST` with
  the body `List-Unsubscribe=One-Click` (RFC 8058). That turns this
  notification type off at this address. Notifications of that type still
  waiting to go to the address are dropped from the queue.

One click changes only that type at that address. When the patron had
no saved choice for the type, the defaults minus this address are saved
as their choice; otherwise the address is taken out of the saved choice.
The patron's other types and addresses, and the inbox, stay as they
were, and the patron can turn the address back on in their settings.
Repeating the click changes nothing more.

The token names the patron, the address and the type, and is signed with
a key derived from the library's master key, so it works on every shared
branch of the library and cannot be changed to name anything else. It
grants nothing but this one change, and it stops working when the
address is removed. A link that can't be used gets the same neutral page,
and repeated bad links from one client are throttled like failed
sign-ins (in a separate count, so they never lock the client out of
signing in). Request logs record these paths as `/unsubscribe/{token}`,
never the token itself, and log redaction removes the token from any
quoted unsubscribe link, including one a notifier plugin echoes. The design is recorded in the
[one-click unsubscribe ADR](../adr/one-click-unsubscribe.md).

### What suggestions led to

A library can learn whether the books it suggests get opened, without any
outside service. It is off for each patron until they turn it on under
**Settings > Your account > What suggestions led to**:

| Choice | What it does |
| --- | --- |
| Remember books I open from suggestions | Links in book emails say which email they are from, and a visit is recorded when the patron, signed in, uses the page. Books opened from Discover's shelves count too. So does whether they then wished for, got, started or finished the book. |
| Let them count a little toward my taste | A visited book counts for at most a sixth of a wish in their suggestions (see [Visits](../internals/taste-evaluation.md#visits)). |
| Count opened emails | Book emails carry an invisible picture, counted for everyone together. |

None of these changes which messages a patron gets. Turning the first off
deletes what was recorded about them.

Such a link is the page's ordinary address with readable parameters, such as
`https://library.example/series/se_1?utm_source=bookclerk&utm_medium=email&utm_campaign=follow_new_title&utm_id=2026-w52&utm_content=series-se_1`.
They name the kind of message, its week and the place in it, never the
patron. Bookclerk takes them out of the address bar when the page opens. A
forwarded, altered or repeated link counts for nobody, and neither does a
mail scanner that opens it. Only links in email to the patron's own address
carry them, in messages about a follow's new titles (`follow_new_title`) and
about one new book in the library (`new_books`); a message that counts many
books links to the library and carries none. Links that sign someone in, invite, verify, recover or
unsubscribe never do.

Administrators have a switch for each part of it, and the totals, under
**Settings > Book messages**:

- **Record books opened from suggestions** is on, for the patrons who
  agree.
- **Estimate opened emails** is off. It needs a public origin that starts
  with `https://`; without one, mail goes out without the picture. The
  number is an estimate: many mail apps block pictures, and some load them
  before anyone reads the message.
- The totals are per kind of message and week. What patrons were
  sent and opened shows once at least three patrons who agreed are in the
  row, so it is never about one person. The estimate of opened emails
  needs three patrons who agreed to that.

> [!NOTE]
> A clerk (an app that signs in to the library) can report visits too: when
> it opens such a link for a signed-in patron who then uses the page, it
> sends `POST /api/me/engagement/visits` with the parameters and the path.
> The answer is always empty, whether or not the visit counted.

The design is recorded in the
[link attribution ADR](../adr/link-attribution.md).

## The bell, browser and desktop notifications

Every signed-in library user has a bell in the web app's top bar. It shows
their newest inbox entries and how many are unread; opening an entry marks
it read and goes to the page it links to, and **Mark all read** clears the
rest.

The bell follows the inbox and nothing else. The web app hears about new
entries on the `notifications` [live topic](sign-in.md#live-updates),
which changes whenever an entry arrives in any inbox or someone reads one,
and then re-reads `GET /api/me/notifications/inbox`. It also re-reads
every minute while the live connection is down.

A person can also turn on alerts for one device from the bell:

- **In a browser**, **Show browser notifications on this device** asks for
  the browser's permission. New unread entries then show as browser
  notifications while the app is open in a tab that does not have focus;
  clicking one focuses the tab and opens the entry's page. Turning it on
  shows a first one, **Notifications are on**, so you can see that they
  arrive. A browser that blocked the site says so, and only its site
  settings can undo that; one that can't show them from a page says that
  too.
- **In the desktop window**, **Show system notifications on this device**
  posts each new unread entry as a native notification (D-Bus on Linux,
  the notification center on macOS, a toast on Windows) while the window
  is not focused. See [the desktop window](../contributing/ui/README.md#the-desktop-window).

The choice is remembered per device, in the browser's storage. Entries
that were already in the inbox when the page loaded are not announced
again, and several open tabs show one alert per entry, not one each.

A plugin can only raise a patron notification for a patron who holds the
store account the plugin is working for, so a store plugin cannot message
people outside its own account.

## The webhook notifier

The first-party `webhook` plugin posts each notification as JSON to a URL,
signed per the [Standard Webhooks](https://www.standardwebhooks.com)
scheme, so any service that can check a signature can receive it.

To set up a channel:

1. Make a signing secret: `whsec_` followed by 24 to 64 random bytes in
   base64, for example `whsec_$(openssl rand -base64 32)`. Give the same
   secret to the receiver.
2. Install the plugin and approve its network grant. It asks for any
   public website (`*`); deny that and approve the receivers' hosts
   instead if you prefer. A receiver on a private or loopback address
   also needs that address's CIDR in the grant.
3. Set the instance's `url` setting to the receiver's URL (`https://`, or
   `http://` on a network you trust) and its `signing_secret` secret to
   the secret.
4. Add the instance as a channel and send it the `test` notification.

Patrons can use the same plugin for their own endpoints once an
administrator offers it: a personal address holds a `url` and a `secret`,
sealed in the library database, and the patron sees only the URL's host.

Each delivery is one `POST` with these headers:

| Header | Value |
| --- | --- |
| `webhook-id` | `msg_<notification id>_<destination id>`: the same on every retry to one destination, so a receiver can drop duplicates |
| `webhook-timestamp` | When it was sent, in Unix seconds |
| `webhook-signature` | `v1,` and the base64 HMAC-SHA256 of `<id>.<timestamp>.<body>` under the secret's key |

The body is `{ "type", "timestamp", "data" }`. `type` is the notification
type and `data` carries the message: `id`, `type`, `severity`, `title`,
`text`, `fields`, `alertAction`, and, when present, `markdown`, `html`,
`link`, `groupKey` and `alertKey`.

The receiver's answer decides what happens next:

- `2xx`: delivered.
- `429`: retried, after its `Retry-After` when it sent one.
- `408`, `425`, `5xx`, a timeout after 20 seconds, or no connection:
  retried on the job's backoff.
- A redirect: failed. The plugin never follows one, so a signed body only
  reaches the URL you set; set the receiver's final URL.
- Any other status: failed for this message.

## The Discord webhook notifier

The first-party `discord_webhook` plugin posts notifications to Discord
through a webhook link: to a shared channel, or to a webhook of a patron's
own. It needs no bot and no Discord application: anyone who may manage a
channel's webhooks can make the link.

To make a link, open the channel's settings in Discord, then
**Integrations** > **Webhooks** > **New Webhook**, and select **Copy Webhook
URL**. To post in one thread, or in a forum channel, add `?thread_id=` and
the thread's id to the end of it.

To set up a shared channel:

1. Install the plugin and approve its network grant, which is
   `discord.com` only.
2. Paste the link into the instance's **Webhook link** setting.
3. Open **Settings** > **Library notifications**, then **Add a channel**.
   Pick the plugin and select **Add**.
4. Open the channel and select **Send a test**.
5. Under **What goes where**, open each kind you want, tick the channel and
   select **Save**.

The same through the web API (see
[Channels and routes](#channels-and-routes-administrators)):

| Request | Body |
| --- | --- |
| `POST /api/notifications/channels` | `{"plugin_instance_id": "…", "label": "Discord"}` |
| `POST /api/notifications/channels/{id}/test` | `{}` |
| `PUT /api/notifications/routes/job_failed` | `{"routes": [{"destination_id": "…", "min_severity": "warning"}]}` |

To let patrons use webhooks of their own:

1. Under **Library notifications** > **What patrons may have sent**, open
   each kind you allow, tick the plugin, pick who may have it and select
   **Save**. The plugin needs no link of its own for this.
2. Each patron opens **Settings** > **Your notifications**, pastes their
   link under **Add a place**, and picks what it gets under **What is
   sent**.

The same through the web API:

| Request | Who | Body |
| --- | --- | --- |
| `PUT /api/notifications/offers/new_books` | Administrator | `{"offers": [{"plugin_instance_id": "…", "default_on": true, "min_role": "member"}]}` |
| `POST /api/me/notifications/destinations` | Patron | `{"plugin_instance_id": "…", "address": {"webhook_url": "…"}}` |
| `PUT /api/me/notifications/choices/new_books` | Patron | `{"enabled": true, "destination_ids": ["…"]}` |

The library's own link and each patron's are sealed with the library key.
The patron sees only the last four digits of the webhook's id afterwards. A
patron who points their webhook at a channel other people read shows them
what it gets.

> [!WARNING]
> Anyone who has the link can post in the channel. Bookclerk
> never logs it. If it leaks, delete the webhook in Discord and
> make a new one.

Each message is one embed: the title, linked to the page in Bookclerk, the
text, the labelled values, and a stripe that is blue, amber or red by
severity, or green once an alert is resolved. Formatting, links and mentions
in a notification's text show as plain characters, and a message never pings
anyone. Text past Discord's limits is cut and ends in `…`. The title has no
link when the library's public address is not set or is a bare name such as
`http://nas:8787`, because Discord may refuse those.

Discord's answer decides what happens next:

- `2xx`: delivered; the log keeps the message's Discord id and, as its
  `place`, the channel or thread it is in.
- `429`: retried, after the wait Discord asks for (one hour at most).
- `408`, `5xx`, a timeout after 20 seconds, or no connection: retried on the
  job's backoff. Discord has no way to recognise a repeat, so a message it
  stored just before the connection broke can appear twice.
- `401`, `403` or `404`: failed. The webhook or thread was deleted, or the
  link is wrong; make a new link.
- Any other status: failed for this message.

## The email notifier

The first-party `email` plugin sends each notification as an email
through a mail server you already use (your provider's SMTP submission
server, or your own). Each message has a plain text part and a branded
HTML part, both quoted-printable so they stay readable in any mail
client.

The HTML part is laid out with [React Email](https://react.email),
rendered inside the plugin with inline styles and tables, so it renders
the same in mail clients that strip styles from the document head. It shows the Bookclerk mark and name, then a card
with the From name, the title, the body and the link as a button labelled
"Open" followed by the From name ("Open your library" when the From name
is `Bookclerk`). The mark travels inside the message as an inline image,
so nothing is fetched when the mail is opened. The colors, fonts, corners
and logo come from [the library's look](look.md); a theme's logo takes the
place of the mark and name. The footer links your
library's home page (from its public origin) and bookclerk.app. Invites
also carry a short introduction to Bookclerk, for recipients who have not
heard of it. When the From name is set and isn't just `Bookclerk`, an
invite's subject names the library by it ("Alex has invited you to
Riverside Library"); otherwise the subject stays "Alex has invited you
to a Bookclerk library". When the HTML a notification brings cannot be
laid out, the plugin sends a plain HTML document instead.

To set up a channel:

1. Install the plugin. It asks for no hosts up front.
2. Set the instance's `server` setting to the mail server, as
   `host` or `host:port` (port 587 when you leave it out), and approve
   the network grant that setting asks for.
3. Pick `security`:
   - `starttls` (the default): connect in the clear on 587 and upgrade
     to TLS before anything else is sent. The plugin stops if the
     server does not offer the upgrade.
   - `tls`: TLS from the first byte, usually on port 465.
   - `none`: no encryption, for a relay on a network you trust. The
     plugin never signs in over it.
4. Set `username` and the `password` secret if the server needs a
   sign-in, `from_address` (the sender), and optionally `from_name`
   (default `Bookclerk`).
5. Set `to` to one address, or up to 10 separated by commas, for the
   channel's messages.
6. Add the instance as a channel and send it the `test` notification.

Patrons can use the same plugin for their own address once an
administrator offers it; a personal address holds one `email`.

Until `server` is set, the plugin reports itself healthy with "no mail
server set yet" and every send fails. Its health check reads the settings
only and never connects to the server.

The plugin is a workerd plugin: its connection to the server goes
through Bookclerk, which allows only the approved `server` destination and
runs TLS for it, checking the server's certificate for its name against
the usual public roots. The plugin signs in only after TLS (`AUTH PLAIN`, or `AUTH LOGIN` when that is
all the server offers), and marks every message `Auto-Submitted:
auto-generated` so mail clients do not answer it.

A patron's own copy of a patron notification also carries
`List-Unsubscribe` and `List-Unsubscribe-Post: List-Unsubscribe=One-Click`
headers and an unsubscribe line in its footer (see
[One-click unsubscribe](#one-click-unsubscribe)).

> [!NOTE]
> Patron mail carries the unsubscribe headers and footer link only when
> the library's public origin is set and is `https`. Separately, large
> mail providers show their own Unsubscribe button for those headers only
> on mail whose DKIM signature covers them. The plugin does not sign mail
> itself, so send through a server that DKIM-signs for your sender domain
> (most providers' submission servers do); without DKIM the headers and
> footer link are still sent, but providers may not offer the button.

### Checking deliverability

An email instance's page in **Settings → Plugins** has **Does the mail
arrive**, with a **Check now** button. It sends the `test` notification,
built as a real one is, through up to three checkers and turns what they
find into a list of recommendations, most urgent first:

- **Postmark spam check** (`spamcheck.postmarkapp.com`) scores the message
  with SpamAssassin. Rules about the sending domain are left to the DNS
  check, since an unsent message has no signature yet.
- **DNS records** (Cloudflare's DNS-over-HTTPS resolver,
  `cloudflare-dns.com`) looks up the SPF record of the `from_address`
  domain and its DMARC record at `_dmarc`.
- **mail-tester.com** (`www.mail-tester.com`) is used only when you set
  `mail_tester_account` to your mail-tester account name. The plugin
  sends a real test message through your mail server to a mail-tester
  address, waits up to a minute for the score, and links the full report.
  It uses one of the account's test credits.

Each checker's host is a network grant you approve in the plugin's network
settings; a checker whose grant is not approved is shown as not run.
Version 0.2.0 of the plugin reaches the checkers over HTTPS instead of raw
sockets, so after upgrading from 0.1 an administrator approves those three
hosts again. The
check uses the saved settings and takes at most about 100 seconds; when
mail-tester has not scored the message by then, the report links its
page so you can read the score there. An
invalid `mail_tester_account` never stops mail: only the check reports
it. Only administrators can run it.

### When a send fails

What the server answers decides what happens next:

- Accepted: the message is **accepted**. The mail server has it; SMTP
  never says whether it reaches the recipient, so neither does Bookclerk.
- A `4xx` reply, no connection, or a server that has not taken the message
  within 25 seconds of the attempt starting: retried on the job's backoff.
- No answer after the whole message was handed over (the connection dropped
  or timed out there): **ambiguous**. The server may have taken it. See
  [Retries](#retries-pausing-and-the-delivery-log) for what happens next.
- A refused recipient (`550`, `551` or `553`): that address does not
  exist. A message to one address fails.
- A channel with several addresses is answered one by one: the log shows
  each address, masked, with its own result. The message goes to the ones
  the server takes, only the ones put off (`4xx`) are tried again, and the
  refused ones are not.
- A refused sign-in: the message fails; check `username` and `password`.
- The network grant for `server` not approved yet: the message fails
  until an administrator approves it.
- Any other `5xx`: the message fails.

The log keeps the server's status codes (`550 5.1.1`), never its text,
which can hold addresses.

### Asking the mail server for failure notices

Some mail servers can mail a notice when a message they accepted cannot be
delivered (delivery status notifications, RFC 3461). Bookclerk can ask for
them:

1. Turn on `delivery_notices`.
2. Optionally set `bounce_address`, the address your mail provider lets you
   use as the envelope sender. Notices go there. Left empty, they go to
   `from_address`.

The request is sent only when the server offers `DSN`. It asks for
failures and long delays and for the headers alone, so a notice does not
repeat the message. It is never made for account mail that carries a link,
such as an invite or a password reset, in case a server returns more than
it was asked for.

> [!IMPORTANT]
> A notice is a separate email to that mailbox. Bookclerk does not receive
> or read it, so the log still says "accepted" after one arrives. Read the
> mailbox yourself, or use a notifier whose service reports results by
> webhook.

`bounce_address` works on its own too: servers that send classic bounce
mail return it there. Leave both settings out for ordinary sending.

## Account mail

Account mail (**Mail to patrons** in Settings) is what the library sends about a patron's own account:
invites, links that verify an email address, password-reset links,
the notice that a password was changed, and the notices of a
[recovery without a second factor](sign-in.md#recovery-without-a-second-factor)
(started, with its cancel link; completed; and the alert to other Owners). It is never routed and
patrons cannot turn it off. It goes through one notifier instance an
administrator chooses, and only plugins that say they can carry it (the
[email notifier](#the-email-notifier) does) can be chosen.

To turn it on:

1. Set up the email notifier as above. Its `server`, sign-in and
   `from_address` settings are all account mail needs; `to` is only for
   channels.
2. Set the library's public address, `integrations.public_origin`. Every
   link in account mail is built from it, never from the address a
   request happened to use.
3. Open **Settings → Signing in → Mail to patrons**, pick the instance
   and select **Send a test** to mail your own address. The page says
   whether account mail is ready and when your mail service last took a
   test. Look in your inbox to see that it arrived.
4. Open **Sent mail** there to see each message of the last 30 days and
   what became of it.

Once it is ready:

- **Invites go by email.** Creating a user with an email address mails
  them the invite instead of handing you a link. **Email an invitation** on a
  user sends a new one. An invite works once and for 7 days, and only
  the newest one works: each send voids the user's other unused invites.
  Using an emailed invite verifies that address. The invite names the
  administrator who created the user or sent it, by display name (or
  sign-in name); one sent with the operator token names no one. The
  notification carries that name in its title and in an `Invited by`
  field. The email notifier drops the field from the message and names
  the inviter in the subject instead, along with the library's From name
  when that name is set and isn't just `Bookclerk`. Invites go out as notification
  type `account_invite` and the rest of account mail as `account_mail`,
  so a notifier can word them differently.
- **Addresses are verified.** When a patron sets or changes their address,
  or an administrator changes it, the library mails a link that verifies
  it. The link works once, for 24 hours, and only while the patron still
  has that address; changing the address marks it unverified again. A
  patron who lost the message can ask for a new one from their profile,
  once every five minutes; requests that overlap record one message,
  and the rest are answered `429` with `Retry-After`. Opening the link
  needs no sign-in.

Each message's link is made by its send job at the moment it is sent.
Only a hash of the token is stored, the link is written nowhere but the
message, the token is registered with log redaction, and the message is
marked sensitive so notifiers never log it.
A send that is retried makes a new link and voids the last.

Account mail is never held back because an earlier message bounced or was
marked as spam: it is how a person gets back into their account. Instead,
when the newest mail to a patron's address was returned, the patron sees it
under **Email** on their account page and administrators see it on the
patron's page, where the address can be corrected. The notice goes away
once the address changes or a later message to it is not returned. A person who
cannot get mail at all still has the other ways in: a passkey, a recovery
code, or an invite link or reset from an administrator.

Account mail retries like any other send (see below). A message whose
user was deleted or disabled, whose address changed before it went out
(checked again in the same write that makes its link), whose notifier no
longer opts into account mail, or that has no public address to link to
is dropped. Each attempt at a message with a link makes a new link and
voids the last one, so a report that an earlier copy arrived doesn't stop
the next and isn't shown. Records of sent account mail, without their links, are kept for
30 days.

The web API:

- `GET` and `PUT /api/notifications/account-mail` read and choose the
  instance (`{"plugin_instance_id": "…"}`, or `null` to turn account mail
  off), with whether it is ready, why not, and when a test was last taken.
- `GET /api/notifications/account-mail/messages` pages the messages of the
  last 30 days, newest first, with who each was for and what became of it.
  It never holds the link.
- `POST /api/notifications/account-mail/test` mails the caller's own
  address.
- `POST /api/users/{id}/invite-email` sends a user a new invite.
- `POST /api/auth/profile/email/verification` sends the caller a new verification
  link.
- `POST /api/auth/verify-email` with `{"token": "…"}` uses a link.

### Password reset

A patron who forgot their password can ask for a reset link from the
sign-in page with **Forgot your password?**. The sign-in page offers it
only once account mail is ready and a test message through the chosen
notifier arrived, so a library whose mail does not work never promises
a link.

1. The patron enters their address. The answer is the same whether or
   not an account has it, and the work runs in a job, so neither the
   answer nor its timing says whether the address is known.
2. When an enabled account has that address **verified**, the library
   mails a link to it, at most one every five minutes per account. An
   unverified address gets nothing, so verify addresses before patrons
   need a reset.
3. The link works once, for 30 minutes, and only while the account still
   has that address verified. A new link voids the last. The password
   does not change until the link is used, so asking for links cannot
   lock anyone out.
4. Opening the link asks for a new password (see
   [Passwords](sign-in.md#passwords)). An account with an
   authenticator app also asks for its current code; one with passkeys
   and no authenticator asks for a passkey. Either account can enter one
   of its [recovery codes](sign-in.md#recovery-codes) instead. A wrong
   code does not use the link up.
5. Saving sets the password, signs every device out (browser and
   elevated sessions, and revokes OpenID refresh tokens) and mails a
   notice that the password was changed. The change is recorded in the
   security audit log as `password_reset_self`, in the same atomic write.
   With a recovery code, that write also uses the code up and removes
   the account's authenticator app, passkeys and other codes, since the
   patron lost them, and the audit row is
   `password_reset_recovery_code`. The patron sets up a new second
   factor after signing in.
6. A patron who has lost their recovery codes too can start a
   [recovery without a second factor](sign-in.md#recovery-without-a-second-factor)
   from the same link instead. It completes after a wait or an
   administrator's approval, and the patron is mailed a cancel link.
   Resetting with a second factor or a recovery code cancels a pending
   recovery.

Links that do not work and wrong codes count toward a per-client limit.
It has the same size as the one for failed sign-ins and a count of its own,
and repeated tries are answered `429` with `Retry-After`. Wrong
authenticator codes also count toward the account, from any address; wrong
recovery codes count for the client only. See
[Too many failed sign-ins](sign-in.md#too-many-failed-sign-ins).
Asking for links has a limit of its own, so asking
several times cannot lock a patron out of the link that arrives. When
the notification queue is full, a request is answered `503` with
`Retry-After` and nothing is queued; the answer is the same for every
address.

Saving the new password, signing every device out and using the link up
happen in one atomic write that repeats the second-factor check, so a
write that does not commit leaves the link working and the password
unchanged, and an authenticator or passkey added after the link was
opened makes saving fail without using the link up. When the database's
reply is lost, Bookclerk sends the same write again and then compares
the stored password with the new one, so a write that did commit is
still reported as a success. If the retry or that check fails too, the
outcome is unknown: the patron sees an error, and the
new password may already be in effect. The password-changed notice is queued
after that write, on a best-effort basis: if it cannot be queued, the
reset, the sign-outs and the audit row still stand, and the failure is
logged.

An administrator can still reset a password from **Settings → All patrons**:
open the patron, then **Get them back in**. **Reset password** signs them out
and shows a link to send them, and **Email a new one** mails them a new invite
instead when they have an address.

The web API (no sign-in needed; the link is the proof):

- `GET /api/auth/password-reset` says whether reset is offered
  (`{"available": true}`).
- `POST /api/auth/password-reset` with `{"email": "…"}` asks for a link;
  it answers `202`, `409` with `reset_unavailable` when reset is off, or
  `503` with `busy` when the notification queue is full.
- `POST /api/auth/password-reset/check` with `{"token": "…"}` checks a
  link without using it and says which second factor it needs
  (`second_factor`: `none`, `totp` or `passkey`), whether a recovery
  code may stand in for it (`recovery_code`) and how many days a recovery
  started from it would wait (`recovery_delay_days`, `null` when it
  waits for an approval).
- `POST /api/auth/password-reset/passkey` with `{"token": "…"}` begins
  the passkey step.
- `POST /api/auth/password-reset/finish` with `token`, `password` and
  one of `totp_code`, `passkey` (`challenge_id` and `credential`) or
  `recovery_code` sets the password.
- `POST /api/auth/password-reset/recovery` with `token` and `password`
  starts a recovery without a second factor and uses the link up; it
  answers `202` with `completes_at` (`null` when it waits for an
  approval), or `400` for an account without a second factor, which
  resets normally.
- `POST /api/auth/recovery/cancel` with `{"token": "…"}` uses a cancel
  link; it answers the same whether or not a recovery was pending.

## Retries, pausing and the delivery log

- A send runs on a node that holds the library database, so deploy each
  notifier instance on at least one such node. A send job for an instance
  that runs only elsewhere, or is deployed but not running, waits in the
  queue for up to an hour; then the job is cancelled and the delivery
  fails, counting toward a pause (or is dropped, if its destination was
  paused meanwhile). The delivery log names the reason: the notifier ran
  on no node that holds the library database. A send that waits that long only because other work
  is ahead of it, while its notifier is running, is left in the queue and
  counts nothing.
- A notifier that does not answer within 30 seconds is retried like one
  that asked to.
- A send whose last answer was lost after the message was handed over is
  **ambiguous**. A channel's message and account mail go out once more,
  since a missed alert or sign-in link is worse than a second copy; after
  two lost answers the delivery ends as ambiguous. A message to a patron's
  own address is not sent again.
- A notifier that asks to retry is tried again after the wait it gave,
  or after a backoff that starts at 30 seconds and doubles up to an hour.
  A delivery makes at most 10 attempts.
- A notifier that refuses a message for good fails that delivery, and so
  does running out of attempts. After 5 failed deliveries in a row its
  destination is **paused**: nothing more is sent
  to it until it is resumed: a channel by an administrator
  (`POST /api/notifications/channels/{id}/resume`), a patron's address by
  that patron (`POST /api/me/notifications/destinations/{id}/resume`). A
  message the service takes for anyone clears the count, even while other
  recipients of it are still tried again. So does a later report about a
  send that had no answer.
- A patron's own address is also paused as soon as its service reports
  that a message **bounced** for good or was marked as **spam**, so nothing
  more is sent there until the patron resumes it. A report about a message
  sent before they resumed does not pause it again. Library channels stay
  on: one bad address in a list is not the channel, and the log shows which
  address it was. Temporary delays never pause anything.
- A delivery whose destination is paused or removed, or whose notifier
  instance is gone, is **dropped**, not sent. So is one whose send job was
  cancelled, and one the host itself cannot render into a sendable
  message; neither counts toward a pause.
- A sweep every minute schedules any delivery left without a job, for
  example when the job queue was full. Each delivery gets one send job:
  once that job is cancelled or ends, the sweep never replaces it, even
  when a cancel lands while the sweep is scheduling it.
- A delivery is written only while its destination still exists and is
  not paused. A patron who removes or pauses an address while a
  notification is being routed loses that one delivery, not the inbox
  entry or the other deliveries.

`GET /api/notifications/deliveries` pages the delivery log, newest first,
optionally for one destination (`destination_id`), for one notifier instance
(`plugin_instance_id`), or only for channels or only for patrons' own
addresses (`kind=channel`, `kind=personal`). A notifier's page in **Settings → Plugins** shows
the same list under **Messages**.

### What the log can tell you

Each delivery has a state, which says what sending it came to:

| State | On the page | Meaning |
| --- | --- | --- |
| `pending` | Waiting to be sent, or Trying again | Not sent yet |
| `accepted` | Handed over | The service took the message; it is not proof that it arrived |
| `delivered` | Delivered | The recipient's own service has it |
| `ambiguous` | Not certain | The answer was lost, so it may or may not have been sent |
| `failed` | Not sent | Refused for good, or out of attempts |
| `dropped` | Not sent | Its destination or notifier went away or was paused |

A notifier whose service calls back can add a `report` afterwards:
`delivered`, `delayed`, `bounced` or `complaint` (marked as spam). Reports
may arrive twice or out of order: each counts once, and an older or milder
one never replaces a worse one. A report about a message whose answer was
lost shows that it was sent after all, so the message becomes `accepted`.
While a message is still `pending`, the log shows that rather than a report
about an earlier attempt.
A report about only some recipients of a message to several is shown with
those recipients, not as the outcome of the whole message.

The catalog (`GET /api/notifications/catalog`) lists what each notifier can
report in `delivery_reports`. The email, webhook and Discord notifiers report
nothing later: email over SMTP ends at `accepted`, and a webhook's or
Discord's `2xx` is `delivered` at once, because the receiver itself
answered.

### Setting up a service that reports results

A notifier for an email API can say what became of each message when the
API calls Bookclerk back. None ships with Bookclerk yet. For a plugin that
declares `delivery_reports`:

1. Set the library's public address (`integrations.public_origin`) to an
   `https` address the internet can reach, and leave `plugins.webhooks` on
   `auto`. Without it messages still go out, and end at `accepted`.
2. Approve the plugin's webhook when it asks.
3. In the service's dashboard, add the webhook URL that the plugin shows,
   choose its delivery, bounce and complaint events, and copy the signing
   key into the plugin's settings.

Requests with a missing, wrong or stale signature never reach the plugin,
and a plugin can only report on messages its own instance sent.

## Limits and retention

- A plugin may raise at most 30 notifications a minute per session (an
  instance has one session per store account it works for); more answer
  `rate_limited`, and refused raises count too.
- A type has at most 32 routes, offers or chosen destinations.
- A raised notification's plain-text body is its fields, one `name: value`
  line each, cut with `…` at 16 KiB; the fields themselves are kept whole.
  A notification whose title, body or fields would not fit the library
  database's cell limit is refused with that limit instead of being
  stored, so the inbox and the delivery log always read back.
- Notifications, their delivery log and inbox rows are deleted after 30
  days by the record retention pass (see
  [Jobs and scheduling](../internals/jobs.md)), with what was reported
  about them. A delivery to several addresses keeps only their masked
  names. So are records of sent
  account mail, and expired verification and password-reset links.
- What suggestions led to is kept for 90 days for each patron who allows it,
  and the totals, which name nobody, for two years. The picture in an email
  stops counting after 30 days.
