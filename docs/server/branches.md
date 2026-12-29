# Libraries and branches

This page is the operator's guide to joining Bookclerk installs together:
letting branches in on a library, joining one from a branch, adding a
branch on the library's own database, and what each side runs and shares.

## Libraries and branches

- A **library** is one library database and the daemons that share it.
- A **branch** is a separate Bookclerk install, with its own database and
  its own operator, that joins a library to do work for it. It runs the
  library's scans and acquires on its own machine and sends the results
  back. A branch never holds the library's database credentials or DEK,
  and it runs one of the library's plugins only after its own operator
  approves it.
- A **shared branch** is the other way to join: an empty install that
  shares the library's database and keys and serves the same library. Its
  operator is the library's operator. See
  [Shared branches](#shared-branches).
- A **clerk** signs in to a library as its person with a **library
  card** and shows that library's books, the person's own marked. It isn't a node: the library
  never sends it work, and it holds no node key. See
  [Library cards](sign-in.md#library-cards).

The web UI says *library* and *branch*. The code, the API and the CLI keep
the older names:

| Web UI | Code, API and CLI |
| --- | --- |
| Library | Library (`libraries`) |
| The library's own daemons, shared branches included | Shared nodes (`kind = shared`) |
| Branch | Branch node (`nodes`, `kind = branch`) |
| Remote branch, local branch, shared branch | `relationship` on each node: `remote_branch`, `local_branch` or `shared_branch` |
| Branch invite | Enrollment link |
| "Let new branches join" | `core.branch_enrollment` |

The design record is
[ADR: Control plane](../adr/control-plane.md#branch-node-enrollment-and-transport)
(H-4).

## First start

A fresh install, with no Owner or Administrator yet and no library joined,
opens a welcome screen for its operator with two choices:

- **Start a new library**: the usual first run. Settings → All
  patrons adds the first Owner, and you carry on from there.
- **Join a library**: the wizard [below](#on-the-branch-join-a-library).
  The install keeps its own operator, its own database and its own
  consent screen, and needs no local users first.

The desktop app asks one thing first: whether this computer is **a clerk**
(it signs in to a library with a
[library card](sign-in.md#signing-in-with-a-library-card), and keeps nothing
of its own) or **a branch**, which gets the two choices above. A branch keeps
running when its window closes and starts when you sign in to the computer.

The welcome screen is operator-only, reached the way Settings is (loopback,
the tray, or the operator token). Choosing "Start a new library" closes it
in that browser. Later, **Settings → Branches → Join a library** opens the
same wizard.

## On the library: let branches in

1. **Pick a transport.** Branches reach the node API over TLS, except on
   loopback. Set `integrations.public_origin` to the address branches will
   use (the same one people open the library at), and choose a
   `[daemon.node_api]` mode: `acme`, `proxy`, `self_signed`, `tunnel` or
   `loopback`. With an [ingress plugin](ingress.md) (`tunnel` mode) the
   plugin reports the address, so `public_origin` can stay unset.
   The modes, their required settings and what each refuses are in
   [Configuration → Branch nodes](configuration.md#branch-nodes).
2. **Let new branches join.** **Settings → Branches** (operator or Owner)
   has the switch, on by default, and shows the address to join. In
   `self_signed` mode it also shows the certificate fingerprint that a
   joining operator checks.

> [!IMPORTANT]
> There is no plain-HTTP fallback. A LAN address over plain HTTP gets
> `403 transport_insecure`. In `acme` and `self_signed` mode the TLS
> listener serves the whole web app, not only the node API, because a
> joining branch's user signs in there.

To stop new branches joining from the command line:

```sh
bookclerk config set branch_enrollment.enabled false
```

Turning it off stops new sign-ins and invites. Branches already joined
keep working.

### What a branch is trusted with

A branch's node appears among the nodes (`bookclerk nodes list`,
`kind = branch`), owned by the user who signed in, or the invite's user.
**Trust follows that user's role**:

- A Member's branch receives only jobs whose store accounts
  belong to that user.
- An Administrator's or Owner's branch may receive any job, once
  [confirmed](#confirming-a-trusted-branch) for them, but takes
  only that user's own work unless the branch's operator turns on
  **Download for other members** for the library (see
  [Work settings on the branch](#work-settings-on-the-branch)).

A branch that joined while its owner was a Member stays a Member's branch
when they become an Administrator or Owner. **Settings → Branches** then
shows **Confirm this branch** on it, and
[the same second factor](#confirming-a-trusted-branch) gives it the new
role's work.

#### Branches of patrons with a reading limit

A patron always sees the books they own, even ones their
[reading limit](../guide/sharing.md#limit-what-a-patron-sees) would hide.
Their own branch runs on their own computer, so the library doesn't take
its word for what they own. While a Member has a reading limit (rules, or
explicit books hidden), set for them or as the library's default, their
branch:

- receives no scans. The library's own nodes, or a confirmed branch of an
  Administrator or Owner, scan their stores instead.
- shares no books and answers no catalog questions. Books it shared
  before are withdrawn, as when a branch
  [stops sharing](#branches-of-branches).

It keeps downloading the patron's own books and syncing their listening.

> [!NOTE]
> When a limit is first set, books the patron's own branch had last
> reported are hidden until the library's next scan of that account finds
> them in the store. That scan lists the whole account again.

#### What a Member's branch can change

A Member's branch scans its owner's stores and may share its books, but it
can't change a title the library already knows. What it reports adds the
product and shows who has it. The title, authors, series, description, cover
and identifiers stay as the library, or an Administrator's or Owner's branch,
found them. The same holds for books a Member uploads.

A book only a Member's branch has reported shows that branch's details. They
are replaced when the library finds the same book in a store itself. If the
two disagree about which book a product is, the library files the product
again by what it found.

> [!NOTE]
> The library's scan takes a book over only when it accounts for every
> identifier the branch gave it. Until then a patron with a reading limit
> doesn't see the book just because they own it. An Administrator can still
> share it with them through their limit.

Revoke a branch at any time from **Settings → Branches** or with
`bookclerk nodes revoke <node_id>`. Its socket closes with 4403 and it
stops dialing.

### Remote and local branches

Each heartbeat a branch sends carries its own `integrations.public_origin`
when its operator set one. The library keeps it when it is a plain
`http` or `https` origin (no path, query or user) of at most 255 bytes,
and shows it as the branch's `status.public_origin`:

- A branch that reports an address is a **remote branch**: a core branch
  other installs can reach.
- A branch that reports none, or one the library does not keep, is a
  **local branch**.
- The library's own daemons, shared branches included, are **shared
  branches** whatever they report.

**Status**, **Settings → Branches**, `GET /api/config/nodes` (`relationship`)
and `bookclerk nodes list` show the label. It follows the latest heartbeat,
so a branch that sets or clears its address changes label within one
heartbeat, without joining again. A remote branch and a local branch are
trusted, and work, the same way.

### Branch invites

Joining with a sign-in needs no link. A branch invite is the other way in,
for a branch whose operator can't sign in to the library themselves.

To make one in the web app:

1. Open a patron in **Settings → All patrons**, then choose
   **Add a branch**. The operator or an Owner may make one for anyone.
   Every signed-in user also has **Add a branch** in their own menu, for
   a branch of their own. An Owner or Administrator confirms with a second
   factor, as for [a trusted branch](#confirming-a-trusted-branch).
2. Copy the invite. The dialog shows it **once**, with a countdown to
   expiry (24 hours by default).
3. Hand it to the branch's operator over a private channel.

Below the invite are the user's outstanding invites, each with its expiry
and **Revoke**. Listings never carry a secret.

On the command line, this prints one invite once:

```sh
bookclerk nodes invite --user riley --ttl 24h
```

An Administrator whose **Invite branches** switch an Owner turned off is
refused (`403`); see
[Sharing](../guide/sharing.md#limit-what-an-administrator-may-do).

An invite looks like
`<public_origin>/enroll#bcn1.<link_id>.<secret>.<library_key>[.<spki_pin>]`.
It is a single-use secret:

- The secret sits in the URL fragment, so proxies and access logs never
  see it. The branch never sends it either: it proves it holds the invite
  with a signature.
- The database keeps only a public key made from it.
- It names [the library's own key](#the-library-key), so the branch knows it
  reached the right library.
- It expires, and it can be revoked.
- The dialog's answer is sent `Cache-Control: no-store`. The invite is
  never kept in stored SPA state or logged, and is dropped when the
  dialog closes.

### The library key

A library has a key of its own, separate from its TLS certificate. A branch
keeps the public half when it joins and refuses answers the key did not
sign. A reverse proxy or a tunnel in front of the library therefore can't
hand the branch keys of its own to read store sign-ins with.

- **Invites** carry the key, so nobody has to compare anything.
- **Signing in** takes the key the library shows on that first visit, which
  you can compare with **Library key** on the library's **Settings →
  Branches** page. The sign-in itself still passes through whatever ends
  the library's TLS. If a tunnel or proxy that you don't trust sits in front
  of the library, join with an invite.
- **A changed key** stops a sign-in (`library_key_changed`). If the library
  really was set up again under the same address, join it with a new
  invite.

The key does not hide everything from such a proxy: it can still read the
web pages it carries, including passwords typed at the library's sign-in
page.

## On the branch: Join a library

Open **Settings → Branches → Join a library**, or the welcome screen.

1. **Address.** Enter the library's address: `https://library.example`,
   or `host:port`, which means `https://`. This daemon, not the browser,
   reads `GET <library>/api/node/v1/info` under the transport policy. That
   gives the library's name, its canonical origin, its transport mode, and
   whether it lets new branches join.
   - If you typed another spelling of the library's address, the wizard
     offers the one it answers to.
   - If the library isn't accepting new branches, the wizard says so and
     stops.
2. **Fingerprint** (self-signed libraries only). The wizard shows the
   fingerprint of the certificate the library presented. Check it matches
   the one on the library's **Settings → Branches** page and tick "It
   matches". The fingerprint is pinned with the link (trust on first use).
   Other modes need the certificate to chain to the public web roots.
   The wizard also shows [the library's own key](#the-library-key), which
   you can compare on the same page.
3. **Sign in.** Name the branch (the library's users see this name; it
   defaults to this machine's name) and choose **Sign in to <library>**.
   The browser goes to the library, which shows its normal sign-in
   (password, SSO, passkey, MFA) and then asks: "Let **<branch>** join
   **<library>** as yours?" The page says what joining means: the library
   can send that branch work for your accounts, and the branch's operator
   approves each plugin. Choose **Allow** or **Deny**.
   - When the answer goes to another computer, the page names its address
     and asks you to check it. Allow it only if you started joining from
     there; nobody needs to send you a link to this page.
   - An Owner or Administrator also
     [confirms it's them](#confirming-a-trusted-branch).
4. **Connected.** The library sends the browser back to this install's
   `/join/callback`. The daemon finishes the join and starts the branch's
   connection at once, with no restart. The page shows "Connected to
   <library>" with a link to the
   [plugin requests](#consent-what-the-library-may-run-here).

**I have an invite**, the wizard's second tab, takes a pasted branch
invite instead. The SPA sends it straight to this daemon in a POST body
and keeps nothing. A pinned invite trusts exactly the library's
self-signed key.

### Confirming a trusted branch

A branch follows its owner's role. A Member's branch runs only
its owner's work, so allowing it takes one click. The branch of an **Owner
or Administrator** can be given any patron's work, with the store sign-ins
that work needs. Allowing one therefore needs a fresh second factor on the
same page: the 6-digit code from your authenticator app, or your passkey.

The same confirmation gives a branch that joined while you were a Member
the work of your new role (`POST /api/config/branches/confirm`).

If your account has neither, set one up first: the page can't allow the
branch until you do. Too many wrong
tries lock the confirmation for a few minutes, and refusals are recorded in
the security audit log.

A [branch invite](#branch-invites) asks for the same when an Owner or
Administrator makes it, and for nothing more when it is used. Three ways in
ask for no second factor, because they already have full control of the
library: the operator, an Owner elevated to operator, and
`bookclerk nodes invite`, which runs on the library's own server.

### How the sign-in works

The library is already an OAuth authorization server (`/oidc/authorize`).
Joining uses it with one built-in public client, `bookclerk-branch`:

- It is never stored with the registered clients, and that id can't be
  registered.
- Its redirect URI must be a loopback URL (RFC 8252) or an `https://` URL.
- Its only scope is `node:enroll`, and it needs an S256 code challenge.

The exchange runs in five steps:

1. **Start** (`POST /api/config/join/start`, operator only). The joining
   daemon makes the PKCE verifier, the `state`, and the node's Ed25519 and
   X25519 key pairs, and keeps them sealed in a **pending join** for 10
   minutes. It answers only the authorize URL. The redirect URI is this
   install's own `/join/callback`.
2. **Consent** (on the library). `/oidc/authorize` checks the request and
   sends it to the consent page `/join/approve`. A malformed request is
   refused there and never redirected. Allowing checks that the signed-in
   user is active, that new branches may join, that the connection
   passes the transport policy, and, for an Owner or Administrator, that
   the confirmation (`step_up`) is right. Then it issues a single-use code that
   lives 60 seconds.
3. **Callback** (`POST /api/config/join/callback`). The SPA relays `code`
   and `state` to its own daemon. The daemon takes the pending join for
   that `state` (once) and redeems the code with the verifier only it
   holds. The code alone is useless, so no enrollment secret passes
   through the SPA.
4. **Redeem** (`POST <library>/api/node/v1/enroll/oauth`). The library
   consumes the code and checks its client, redirect URI, scope and
   verifier. It checks again that new branches may join and the user is
   active. Then it runs the **same canonical redeem batch** as an invite:
   one `nodes` row (`kind = branch`, owned by the signed-in user),
   `node_credentials` and a receipt.
5. **Done.** The daemon checks that the answer names the library it read
   and is signed with that library's key.
   It seals both private keys into its `encrypted_secrets`, records the
   link in `library_links`, and starts the link's client. A library card
   this install held for the library is signed out, as with
   `POST /api/config/clerk/sign-out`: the branch replaces it. The answer's
   `replaced_card.card_removed` says whether the card is gone here (if not,
   it stays under Library cards and the branch join still stands), and
   `replaced_card.library_signed_out` whether the library ended the card's
   session too. An invite join does the same.

`POST /api/config/join/start` `{ from_card }` (a library id instead of
`address` and `fingerprint`) joins a library this install holds an active
card for. The address and pinned certificate come from the card, and the
branch name defaults to the card's name. The library must still answer
with the same library id (409 `origin_mismatch`) and certificate (409
`fingerprint_unconfirmed`). It can't be a shared branch join (400
`invalid_request`), and a library with no such card answers 404
`not_found`. In the web app this is **Make this server a branch** beside
a card in Settings → Other libraries → **Library cards**.

A clerk's library card uses the same authorization server with a
second built-in public client, `bookclerk-clerk` (scope
`library:member`). Its code is redeemed at `POST /api/clerk/v1/token`
for a session token, not at the node API, and no node row is made. See
[Library cards](sign-in.md#library-cards). A branch patron's
[patron link](sign-in.md#patron-links) uses the same client with the
scope `person:sync`.

### Store connections that follow the person

On the consent page the user may tick **Bring my store connections to this
branch** (off by default). The page lists the user's connected store
accounts and which of them would travel.

- **What travels.** The user's own connected store accounts whose
  storefront declares `credentials = "shareable"` in every `plugin.toml`
  the library knows for it, discovered or installed (see
  [`credentials`](../plugins/manifest.md#credentials-storefronts)), and
  those of a single-keeper store, such as Audible, that no other branch
  keeps yet. The branch then keeps that account fresh for the library
  (see [One refresh keeper](#one-refresh-keeper)). At most 64 accounts go
  with one join.
- **How.** The choice is kept on the enrollment link. The redeem answer
  carries the accounts and their secrets as one bundle sealed to the
  branch's X25519 box key (the same sealed box as the bootstrap for a shared branch,
  with its own associated-data domain). A retried redeem answers it
  again, but only while the user is still active and the branch has not
  been revoked. The library records each account as sent to that node in
  `account_shares` and audits `branch_connections_sent` (without the
  secrets). A bundle that can't be made is logged and left out: the
  branch still joins.
- **On the branch.** The daemon opens and checks the bundle, then keeps
  each account for the Owner who signed in to run the join, or else the
  branch's single active Owner. Each account is one atomic batch: the
  account row, its secrets re-sealed with the branch's own key, the link
  to the person, and a `received` row in `account_shares`. An account
  the person already has there keeps its own credentials but still gets
  the `received` row, so disconnecting everywhere reaches that library
  too. An account already linked to someone else on the branch is left
  as it is, and one
  that came without a secret is not added. The join's answer counts what
  was added, already there, taken, or not kept.
- **The branch operator's rule.** Each operator decides whether members
  may connect store accounts there with the **Link store accounts**
  member control, for every member (**Settings → What patrons can do**) or
  one (their page in **All patrons**; `PATCH /api/users/default-controls` and
  `PATCH /api/users/{id}/controls`; see
  [Sharing](../guide/sharing.md#limit-what-a-patron-may-do)). It is on
  by default and nobody can change their own. An Owner or the operator
  can turn it off for one Administrator too; Owners are never limited. A member it is off for adds nothing from a join,
  and the connect routes answer `403`. A sign-in that finishes after the
  control was turned off is not linked, and an account it newly stored
  (or found revoked) is revoked again and its secrets deleted. That
  cleanup, an allowed sign-in's link and a revoke of the same store
  account each take the account's write lock (`bookclerk_slots`) first,
  so an allowed sign-in of the same account either links before the
  cleanup (which then keeps it) or finds its credentials gone and asks the
  member to sign in again. A join already adding accounts when the control
  is turned off (or the member is disabled) stops: each account is added
  in its own batch that checks the member's controls again, and the ones
  not yet added count as not kept.

### Adding connections later, and disconnecting everywhere

A branch's person can add store connections to a library the branch
already joined, and take one back from every library at once. The join
binds each link to its person: the Owner who signed in to run the join,
or else the branch's single active Owner (a join that can name neither
binds nobody). Only an active Owner may call these routes, and only
through the links they joined: anyone else, or an add through another
Owner's link, gets `403 not_branch_person`, and a disconnect leaves other
Owners' libraries alone.
Each call to a library is bounded at 12 seconds, inside the routes'
30-second deadline; the branch runs one such request at a time, so an
offer never reaches a library after a disconnect reported the account
gone.

- **Add to a library.** On the branch, **Accounts** shows **Add to
  *library*** beside each connection
  (`POST /api/config/join/connections` with `{library_id, accounts}`, at
  most 64). The branch picks the person's own connected accounts, records
  each as sent to `link:<library id>` in
  `account_shares`, and sends them over the link's socket as
  `accounts.add`: one bundle sealed to the connection's owner box key from
  `welcome`, bound to the library and node ids under its own
  associated-data domain, so a joining bundle never opens as an offer.
- **On the library.** The library keeps the accounts for the user its node
  row names as the branch's owner (the user who let the branch join),
  under its own per-member rule, exactly as a branch keeps a joining
  bundle: one guarded atomic batch per account, a `received` row against
  `node:<node id>`, and an audit row `branch_connections_added`. Accounts
  of storefronts not installed there are not kept, nor single-keeper
  accounts another branch already keeps. The answer,
  `accounts.added`, counts what was added, already there, taken, or not
  kept, and whether the rule refused them all. The library handles
  `accounts.add`, `accounts.remove`, `accounts.update` and the
  connections a join sends one at a time, so two branches never both
  become an account's keeper. It refuses a branch's request
  (`superseded`) unless the connection it came on is still the branch's
  live one, so a request the branch gave up on can't land after a later
  one.
- **Disconnect everywhere.** **Revoke everywhere** on the branch
  (`POST /api/config/join/connections/disconnect` with
  `everywhere: true`) disconnects it on the branch first, then sends
  `accounts.remove` up every link the account was shared with, in either
  direction, all at once. A link the branch left or lost is named in
  `unreached`. Each library removes the person's links to the account and, in
  the same atomic batch, deletes its secrets and marks it revoked when no
  other member's link holds it. When it is the only holder, the library
  first marks the account revoked, so a scan still running can't write
  more, then removes its holdings (each with a `holding_removed` event)
  and its scan checkpoints, as any revocation does, and only then the
  links: a failed step is retried by disconnecting again. A library that can't be reached is named
  in the answer's `unreached`, and the account stays connected there.
  **Revoke here** (or `everywhere: false`) disconnects it on the branch
  only.

### One refresh keeper

A single-keeper store (Audible) breaks a sign-in that two places refresh
on their own, so each such account has one keeper per library. Which side
keeps it follows from `account_shares`: the library sees the branch it
first recorded the account against (`node:<id>`), and that branch sees a
share with `link:<library id>`. A library with no such share keeps the
account itself.

- **On the branch.** The branch's copy is the one that refreshes: Accounts
  sign-ins, refreshes its own scans hand back, and refreshes a job for
  that library hands back are all saved there. Once a minute, and each
  time the link connects, the branch looks for accounts whose secrets
  changed since what it last pushed, and sends each up the link as
  `accounts.update`: one account sealed to the connection's owner box key
  like an offer, with a revision above the last one it sent there. Any
  secret write counts as a new sign-in (the branch compares a fingerprint
  of the secrets, not their times), so neither a clock that went back nor
  two writes in one millisecond can hide one. A push the library applies
  is recorded so it isn't sent again; one it already had a revision for
  (`stale`, as after a lost answer) is sent again above it.
- **On the library.** The library applies a push only from the account's
  keeper, for the person who owns the branch, and only when its revision
  is newer than the last one applied (`account_credential_revisions`), in
  one guarded atomic batch, and audits `branch_sign_in_applied`. A push
  retried or overtaken by a newer one changes nothing. Once the keeper's
  first push is applied, the library doesn't save its own scans' refreshes
  of the account, and refuses a job's write-back of it (`kept_by_branch`),
  so neither overwrites the keeper's newer sign-in. Until then the library
  keeps refreshing it itself, so a branch that was sent the account but
  couldn't keep it (no Owner to keep it for, or its member rule refused it)
  never leaves it stale.
- **The first push.** A branch's first push can come from the copy the
  library sent it while the library saved a newer refresh since. So until a
  push from the branch is applied, the library answers one whose secrets
  differ from its own with `reconcile`, carrying its own sign-in sealed to
  the branch's box key, whenever its secrets were written after it last
  sent the account there. When the branch's copy is still the one it was
  sent (none of its secrets written since it arrived), the branch takes the
  library's sign-in, guarded on that in one atomic batch, and pushes it
  back, which matches and is applied. Otherwise the branch's own sign-in
  is newer, and it pushes it again marked `keeps_own`, which the library
  applies.
- **Refreshing ahead.** The library's own scans, downloads and quality
  checks of a kept account never refresh it at the store: the host tells
  the storefront so (`refreshKeptElsewhere`), and the storefront uses the
  access token as it is. A job the library hands to another host with the
  sign-in carries the same instruction: the work frame lists the kept
  accounts (`refresh_kept_elsewhere`), and that host sets
  `refreshKeptElsewhere` on its scans, downloads and quality checks of
  them. The keeper itself is not told, since its own refresh is the
  account's. So the keeper refreshes it ahead of time. Each
  pass, before it looks for newer sign-ins, the branch asks the storefront
  to refresh any kept sign-in whose access token expires within 30 minutes
  (`refreshCredentials`) and pushes the result, so the library gets it
  before the old one lapses. The refresh holds the account's refresh lease
  until its result is stored, so no other refresh Bookclerk asks for, such
  as one before a scan or download, renews the same sign-in at the same
  moment. A storefront that renews a sign-in on its own inside a scan or
  download is outside that lease. A storefront that says when its token
  expires is asked again 30 minutes before that, and otherwise every 15
  minutes.
- **When the keeper was away.** If the branch was offline and the token
  expired anyway, the library's call fails with a sign-in error and the
  library marks the account (`account_credential_revisions.refresh_wanted_at`).
  A handed job fails the same way on its host, with the error kind
  `refresh_kept_elsewhere`, and the library then marks each kept account
  it handed with that job.
  The branch reads the marks each pass (`accounts.refresh_requests`),
  refreshes those accounts at once and pushes them, and the push that
  applies clears the mark. Nothing waits for the other side: no lock and
  no check-in, since either side may be offline.
- **Elsewhere.** A kept account travels back only to its keeper, never to
  a second branch, and a second branch's offer of it is not kept.
- **A new keeper.** When the account is disconnected everywhere on the
  library (no member's link holds it), the library forgets its keeper, so
  the branch the person adds it from next keeps it. Adding it again
  from a branch makes that branch push its current sign-in again, even
  an unchanged one, so the library takes it as keeper anew. A push the library
  doesn't take from the branch yet (`not_shared`, as when it overtook the
  branch's offer) is sent again on the next pass.

Disconnecting on a library does not yet reach its branches.

> [!NOTE]
> A retry of the same exchange (a lost answer) replays the same node, and
> two concurrent redeems still make one node. Anything else, such as a
> used, expired or unknown code, or a wrong verifier or redirect URI, is
> `403 enrollment_refused`.

### On the command line

```sh
bookclerk libraries join --url https://library.example [--name "Den PC"] [--fingerprint <fingerprint>]
bookclerk libraries join             # prompts for a branch invite
bookclerk libraries join < invite.txt
bookclerk libraries list             # library id, origin, node id, state
```

`--url` is the same sign-in, for an operator with a browser on the same
machine. The command:

1. Prints the authorize URL, and opens a browser when it can (set
   `BOOKCLERK_NO_BROWSER=1` to stop that).
2. Listens on a loopback port for the library's answer, for 10 minutes.
3. Records the link.

A self-signed library's fingerprint is confirmed with `--fingerprint` or
by typing `yes`.

Without `--url`, `join` reads a branch invite from stdin or a prompt. It
never takes an invite on the command line, so the invite stays out of
shell history and process listings.

A running daemon picks up a link joined on the command line within 30
seconds. From then on the daemon connects to the library, heartbeats every
30 s, and reconnects with backoff (1 s up to 60 s) whenever the connection
drops, resuming any job it still holds.

### A person's state on every library

A person's own activity follows them across the link. Listening progress
(the current place and the furthest one heard), bookmarks, finished marks,
reading status and dates, ratings, reviews, tags, followed series and people, and books left out of their taste, made
on the branch, show on the library, and the other way round. Each
library's Discover reads them from its own tables. The join page says so;
joining is the consent, and there is no
separate switch.

- **Who.** The branch's user the link is bound to and the library user
  who owns the branch's node. Any other patron of the branch links their
  own account on the library with a
  [patron link](sign-in.md#patron-links): a `person:sync` sign-in that
  carries only their own state, over the clerk socket.
- **How it travels.** Each change becomes a person record with a version
  (milliseconds, a counter and the library that made it). The branch
  pushes its records over its socket (`person.push`) and pulls the
  library's (`person.pull`) when it connects, after each change, when the
  library says records wait, and every five minutes. Where the newer of
  two records wins, a record that changes nothing is not passed on, so a
  library and a branch, or two libraries the person reaches through one
  branch, end up the same without sending a change back.
- **How a book is matched.** By global catalog id when both sides have
  one, otherwise by ASIN with marketplace, store product id, OpenLibrary
  id or an ISBN that reaches one work. Titles are never compared. A
  position or bookmark carries over only to the same edition (same
  catalog edition id, ASIN or OpenLibrary edition) whose runtime is known
  on both sides and within 1%, or one minute for short books (it waits
  while the receiving library does not know the length yet). A record for
  a book, series or person the receiver does not know yet waits until it
  does, and so does one past a limit (follows, left-out books, bookmarks
  in a book) until there is room.
- **Changes on both sides.** When the same thing changes on two installs
  while they are apart, the later change wins on both once they talk
  again.
- **Discover picks.** At most every 30 minutes the branch sends the
  person's stored Discover feed (`discover.feed`) and gets the library's
  back (`discover.cards`). Each side ranks the other's picks with its own
  taste, beside its own store suggestions, as "Picked from the stores of
  …" with that store's link and price. A pick travels two links at most
  and never back to where it was ranked, and one the other side stops
  naming is gone after two days.
- **One notice for a new title.** When a followed series or person gets
  a new title, whichever side tells the person first says so to the
  other, which then skips its own notice. A side waits 10 minutes before
  telling the person, so both sides learning of the title at once still
  send one notice.
- **What stays.** Listening sessions, imported listening from other
  servers, store accounts and other members' state never cross.
- **Leaving.** Leaving the library or revoking the branch stops the
  exchange and deletes, on each side, what came over that link: its
  records, and any progress, bookmark, mark, follow or choice still as the
  other side wrote it. Leaving also ends every patron link to the library,
  and deletes on the branch what came over each. A patron's **Unlink**
  does the same for their own link.
- **Who can read it.** Each server's operator runs its database and could
  read the rows there.

See the [ADR](../adr/person-state.md) for the design.

## Shared branches

A shared branch is a second (or third) server for the
**same** library. It is a shared node that opens the library's database
with the library's key, serves the web UI, plans jobs, and can take over
maintenance leases when another shared node goes down. Any other branch
keeps its own database; a shared branch has none of its own.

### Who can add one

Only an **Owner** of the library. When an Owner signs in from the Join
wizard, the consent page asks "How should it join?", with **Join as a
branch with its own database** (the default) and **Join as a branch on
this library's database**. Everyone else sees only the branch page.

The second choice is shown but disabled, with the reason, when:

- the library's database is the default SQLite file (only PostgreSQL can
  be opened by more than one server);
- the joining server didn't offer it (it isn't empty, see below);
- the Owner has neither an authenticator app nor a passkey.

### On the joining server

The Join wizard shows **Offer to join as a shared branch** only on an empty
install. That means no users, store accounts, books or joined libraries of
its own, and no `BOOKCLERK_DATABASE_*` environment override of the
database settings.

Ticking it asks you to confirm that the server's own database settings and
keys are replaced. The daemon checks again when the sign-in starts and
when it comes back.

> [!NOTE]
> For any branch on the library's database, install the library's database
> plugin (`postgres`) first.

### Approving

Joining as a shared branch needs a fresh second factor on the consent page: the
6-digit code from your authenticator app, or your passkey. The code the
library issues is bound to the choice, so a code approved for a branch can
never be redeemed for the library's database. Consent and redeem need TLS (or loopback
with both ends on one machine), as for a branch.

### What is handed over

In its redeem answer the library sends the `[database]` connection, the
database plugin's own credential (the PostgreSQL URL the library uses)
and the data-encryption key,
sealed to the joining daemon's own X25519 node key.
It never sends the passphrase-wrapped `master.key` file. The browser never
sees either, and neither is logged.

The joining daemon writes them as its own bootstrap:

- `config.toml` `[database]`, without the credential. For PostgreSQL it
  sets `stored_credential = true` in place of `url` or `url_file`.
- `node-identity.json`, with the node id the library recorded.
- `master.key`, wrapped with this server's own `BOOKCLERK_AUTH_PASSWORD`
  (or `[auth].password`) when set, and unwrapped otherwise. When this
  server keeps its key in the OS keychain or `systemd-creds`
  (`[auth].key_store`, or the desktop window's default), the key goes
  into a new item there and `master.key` only names it.
- The database plugin's credential (the PostgreSQL URL),
  sealed with the key and kept in the same store: in `database.credential`,
  or in an item in the OS keychain or `systemd-creds` that it names. A URL
  that carries certificates (`sslrootcert`) can be too large for such an
  item, and then it stays in the file, still sealed with the key. It is
  tagged with its plugin, so no other database plugin is ever handed it.
  Nothing needs setting by hand, and nothing holds the credential in the
  clear. Undoing a failed join deletes it again.

Then `bookclerkd` restarts itself cleanly. It stops its listeners as on
SIGTERM and re-executes the same binary with the same arguments and
environment (on Unix the PID stays the same). It comes back as an owner
node of the library. Sign in there with your library account.

### If the first start fails

The originals of those files are kept, as `<name>.pre-shared-branch` with a
`shared-branch-join.json` record, until that first start opens the library's
database.

If it can't (for example the PostgreSQL address only works on the
library's own machine), the
start tries a few more times. Then it puts this server's own settings,
node identity and key back and stops. To recover:

1. Start it again to run as before.
2. Remove the branch under **Settings → Branches** on the library before
   joining again.

If a join or its undoing is cut short (a crash, a power cut), the next
start finishes undoing it, or refuses with instructions naming each file.

### On the command line

```sh
bookclerk libraries join --url https://library.example --as shared branch
```

`--as` is `branch` by default. With `--as shared-branch` the CLI writes the same
bootstrap files and asks you to restart `bookclerkd`.

### Listing and removing

**Settings → Branches** on the library (operator or Owner) has a card for
every owner node, this server first (`GET /api/config/shared-branches`).
Another user sees only the ones they own.

A card says whether its branch is **Online**, or **Offline** and when it was
last heard from (`live` and `last_heard_at` in `GET /api/config/branches`).
A branch with no name of its own goes by its owner, or by **This server**.

A shared branch that isn't running can be removed there
(`DELETE /api/config/nodes/{node_id}`) by the operator, or by an Owner after
elevating, since removing one deletes its records. Stop Bookclerk on it
first: a branch that heartbeats while it's being removed either keeps its
place (the removal is refused as running) or is removed and then has its
heartbeats refused until it restarts and joins again.

A shared branch that was cut off from the database for a while reads as
not running and can be removed while it still runs. When it reconnects
it notices it was removed: it logs an error, writes no heartbeat and
queues none of the maintenance work a heartbeat queues, so it never comes
back half-registered. Stop Bookclerk
on it, or restart it to register it again.

> [!WARNING]
> Removing a shared branch doesn't take back the database credentials or key it
> held. Rotate them if it is no longer trusted.

Audit events:

- On the library: `shared_branch_authorize`, `shared_branch_authorize_refused`,
  `shared_branch_enroll_refused` and `shared_branch_enrolled`.
- On the joining server: `shared_branch_joined`.
- When one is removed: `shared_node_removed`.

## Consent: what the library may run here

The library deploys plugin instances to the branch as to any node, but the
branch's daemon spawns none of them until its operator approves. Each
deployed plugin shows up as a **request**, with:

- the version the owner wants to run;
- what that version asks for: network mode and domains, TCP targets,
  address ranges, host bindings such as `config`, `secrets` or `kv`, the
  [scopes](../plugins/capabilities.md#scopes-what-a-plugin-learns-and-sends)
  of what it learns and sends, the
  hosts that keep the plugin's own
  [User-Agent](../plugins/capabilities.md#user-agent) with its reason, and
  memory, CPU and disk budgets;
- the archive URL and digest this host would fetch;
- a `request_digest` covering all of it.

```sh
bookclerk libraries consents [--library <id>]
bookclerk libraries approve <plugin_key> --request <request_digest> \
    [--deny-domain cdn.store.example]... [--deny-binding secrets]... \
    [--deny-scope activity.progress:read]... \
    [--deny-own-user-agent api.store.example]... [--deny-network] [--reset]
bookclerk libraries revoke <plugin_key>
```

The same is in the web UI under **Settings → Branches** (operator only; an
Owner sees only the [sharing settings](#branches-of-branches)). It lists
pending requests with their domains, bindings, scopes and own-agent hosts, a deny
checkbox on each,
a deny-network switch, and Approve and Revoke.

The HTTP routes behind it are operator-only:

| Route | Body |
| --- | --- |
| `GET /api/config/library-consents` | → `{libraries, consents}` (links carry ids, origin, state and whether they are pinned; never keys) |
| `POST /api/config/library-consents/approve` | `{library_id, plugin_key, request_digest, deny_domains?, deny_bindings?, deny_scopes?, deny_own_user_agent_hosts?, deny_network?}` |
| `POST /api/config/library-consents/revoke` | `{library_id, plugin_key}` |

### Consent rules

- **Only what is asked for can be approved.** Denying a domain, binding,
  scope or own-agent host the request doesn't ask for is refused
  (`400 invalid_approval`, with the reason in `detail`). Unless network
  access is denied too, so is denying an own-agent host that an approved
  wildcard still covers. A host the owner stops asking for is dropped from
  the approval.
- **A required scope can't be denied.** The plugin can't run without it, so
  leave the request unapproved instead.
- **A denied scope stays denied.** When you approve the plugin's next
  request, the web UI leaves the scopes you denied before unticked, and
  `libraries approve` denies them again and says so. `--reset` forgets them.
  Over HTTP, leaving `deny_scopes` out keeps them denied, and an empty list
  approves every scope the request asks for.
- **You approve the request you reviewed.** `--request` (the UI always
  sends it) makes the approval a compare-and-swap. If the owner has since
  changed the request (another version, grant or archive), the approval
  is refused with `409 approval_refused` rather than applied unseen.
- **Asking for more waits again.** A later version that asks for anything
  outside what was approved is `awaiting_host_reapproval` and doesn't run
  until approved. That covers a domain, TCP target, address range,
  binding, scope, compatibility flag, entrypoint, a larger budget, or network at
  all. So does a version that can't run without a scope you denied. Asking
  for less needs nothing. `libraries consents`, the web UI
  and the API (`pending` on each consent) list what changed since the
  approval, in the same words the
  [local consent flow](../plugins/capabilities.md#upgrades) uses.
- **Platform plugins** are approved automatically
  (`approved_by = "platform"`) only when this host's own install of the
  same platform key is bundled with the same payload digest as the
  owner's artifact, the request stays inside the
  [platform envelope](../plugins/capabilities.md#platform-guests), and
  it asks for no larger budget (memory, disk, CPU, processes, workerd
  CPU time or subrequests) than this host gives its own install of the
  plugin. A request with a larger budget waits for this host's operator
  like any other.
- **Revoke stops work.** A revoke (CLI or UI) is seen within 5 seconds.
  The plugin's held jobs are cancelled and handed back to the owner
  unspent, and none of its jobs is claimed again until approved.

The states are `consented`, `awaiting_host_consent`,
`awaiting_host_reapproval` and `invalid_grant`. The host sends the set of
consented plugin keys with every claim, so the owner never hands it a job
it would refuse.

For an approved plugin, the host fetches the owner's archive over the
signed artifact endpoint and checks its digest. It runs it jailed under
the approved grant through `bookclerk-workerd`, exactly as it runs its own
plugins (see [The guest jail](../internals/guest-jail.md#the-guest-jail)).
There is no in-process fallback.

### Plugin state on a branch

A branch keeps each joined library's plugin state apart from every other
library's and from its own. A guest that runs for a library gets
`plugin-state/link-<32 hex>/<PluginKey fs-id>/data` and `…/tmp`. The leaf
is the first 128 bits of the SHA-256 of that library's id. The
branch's own guests keep `plugin-state/<PluginKey fs-id>/`. So when two
libraries deploy the same plugin, their guests never see each other's
caches, cookies or logins. The plugin code cache under
`plugins/.versions/` stays shared, because it is read-only and addressed
by digest.

The design record is
[ADR: Library catalog network](../adr/library-catalog-network.md).

## What a branch runs

### Scans

The guest's rows come back to the owner in fenced `scan.results` batches,
of at most 200 rows (a row over 32 KiB is skipped). On every batch the
owner:

1. Re-checks the job's fence and the node's trust.
2. Refuses the whole batch if any row names an account outside the job,
   or, for a Member's host, outside that user's accounts.
3. Writes the rows through its own store API.

A host never writes library SQL.

### Acquires

A host takes acquires a person started. Acquires that wait for a store
account's [download pace](../internals/jobs.md#download-pacing), such as
auto-acquire, run only on nodes that share the library database, because
the pace lives there; so do forced and PDF-only acquires. Each title a
host delivers still counts toward its account's pace: the owner records it
when it takes the title.

1. The host asks the owner for the job's titles (`acquire.plan`). As for
   a local acquire, a title whose edition another store account already
   acquired is left out: the library already has its files. When a
   destination added later lacks an acquired title's copy, the shared
   node copies it there itself, from a destination that stores it, when
   the host starts the run, whatever `output.multi_destination` says and
   overwriting nothing. It never asks a store for it. The books only a
   branch shares get their copy from a
   [fill](output.md#filling-a-destination-added-later).
2. The answer, `acquire.targets`, lists the titles still to fetch and every output
   destination deployed on the shared node that answered, each with its own
   naming options (templates, replacement characters, path limits). Each
   title carries its store account's holding id on the owner, which its
   offer names, and its call number on the owner, so the `<call number>`
   naming tag writes the owner's id rather than the host's scratch one.
   It also carries the store listing the acquire needs (store, product id,
   marketplace, title, people, series and dates), read from the owner's
   holdings and editions, and a podcast episode carries its show's
   listing the same way. One answer carries at most 100 titles and looks
   at most 500 of the job's titles. When the owner stopped before it
   looked at them all, the answer's `next` says where to ask again from,
   even if it lists no title (the titles it looked at were already in
   the library).
3. The host acquires each title into a per-title outbox, with one
   sub-directory per owner destination. So each destination's file names
   come out exactly as a local acquire on the owner would name them.
4. The host **offers** the title's copy to the library, as described in
   [Copy offers](#copy-offers). A library that predates offers refuses
   them, and the title fails on the host until the library is updated;
   so does a title whose offer the library refuses, to be retried by a
   later job.
5. Once no title is left, the host sends `complete`. The library ends the
   job only when it finds every title of the job acquired itself (see
   [Copy offers](#copy-offers)).

The host also keeps a copy of each of its owner's own titles in its own
deployed destinations. A title acquired for another member is copied
there only when **Keep copies of other members' books** is on (see
[Work settings on the branch](#work-settings-on-the-branch)). The owner
says which titles are whose with each job.

The host never replaces another book's file to keep its copy. Before it
writes anything, it checks each file name against its own library: when
another edition there already holds one of the names, the host keeps no
copy of the title at all (and so doesn't add it to its own library). The
title is still offered to the owner.

Once the owner has taken one of the owner's own titles, the host also
adds it to its own library: the title, acquired, with its copy's files,
held by the store account that bought it. This happens only when that
store account is connected on the host to its Owner (for example brought
along when joining). Another member's title is never added, even when its
copy is kept. A title added this way is marked as coming from that
library, so it is never shared back to it. A title acquired for two
libraries is marked for both and shared back to neither.

### Sharing this computer between libraries

A branch of several libraries splits its work between them, so no one
library can take the whole machine.

1. **The machine's job slots** come from the branch's own heartbeat: its
   CPU budget over 0.8 of a core and its memory budget over 512 MiB (what
   one guest is assumed to need), whichever is smaller, from 1 to 16. A
   drained branch (`bookclerk nodes set --drain`) has none, so its
   libraries stop handing it work too. Until the branch records its first
   heartbeat after starting (within seconds) it also has none.
2. **The branch's own work comes first.** Each job its own workers run
   takes a slot.
3. **The rest is split equally** between the libraries it is a branch of,
   one slot at a time in library id order. A library capped below its
   equal share leaves its unused slots to the others.

Each library sees only its share:

- The branch claims no more of the library's jobs than its share. A share
  that shrinks cancels nothing: jobs already running finish, and claims
  wait until enough of them have.
- The branch's heartbeat to that library reports its share of the
  machine's CPU and memory, and of that share only what the machine has
  free now, so the library's scheduler never counts on the whole machine
  or on headroom other work already took. The library then applies its
  own budget for the branch (`bookclerk nodes set` there) as it does for any
  node. The heartbeat also carries the same share of the branch's own
  budget, and the library keeps the smaller of the two, so a library that
  allows more than the branch does never plans more than the branch
  budgeted. For example, a machine with 8 cores, a 40% budget on the
  branch and one library that allows 80% records 3,200 millicores, not
  6,400. Free disk is reported whole.

For example, a branch of two libraries with four slots runs up to two
jobs for each. While it runs one job of its own, the first library (by
library id) keeps two slots and the second gets one.

**Settings → Branches → Work for <library> on this computer** caps one
library: **Equal share** (the default), **None** (no work for that
library), or **Up to N jobs**. B's operator or an Owner of B may change
it. The route is `POST /api/config/join/capacity`
`{library_id, max_jobs}` (required; `null` for an equal share, 0 to 16), and the
listing routes report each running library's `job_share` now.

## Asking the owner for a scan

```sh
bookclerk libraries scan [--library <id>] [--account <id>] [--instance <id>] [--no-wait]
```

The host's operator asks the library to queue a scan, through this
install's running daemon and its link
(`POST /api/config/libraries/{library_id}/scan`, a `scan.request` frame).
It runs as the user who owns this node:

- An Owner or Administrator scanning every account gets one job per
  scan-enabled account, spread over every shared node and host trusted with
  each.
  An Administrator whose **Scan and acquire library-wide** switch is off
  counts as anyone else.
- Anyone else scans only their own accounts. A named account that isn't
  theirs is refused (403).
- A node trusted with nothing (no owner, a disabled owner, or revoked) is
  refused.

The command then polls the jobs (`job.status`), which shows only jobs this
node would be trusted to claim.

## Copy offers

A host acquiring a title for the library offers it one copy of the
title, the best source it has. The library then takes the files through
**its own acquire**: it converts what each destination needs, names
every file itself, records them and marks the title acquired, as it
would after a store download. The host never names a file on the
library.

Which copy an offer carries:

- **The primary destination's packaged copy**, when it's an M4B remuxed
  from the store's audio: the same media type at the store's bitrate,
  with no sample-rate ceiling.
- **The store's audio as delivered**, with its tags fixed up and the
  packaged copy's cover, PDF and sidecars beside it, in every other case:
  an M4B made from a store's MP3, and any MP3 or Opus copy, which may be
  mixed down or resampled at the store's bitrate. The host writes this
  copy into an outbox of its own while it acquires, and embeds the
  title's tags, cover and the store's chapters without encoding it,
  since the library reads chapters only from the audio. Audio in several
  parts carries each part's share of the chapters in its own tags. The
  store's audio is also offered when the primary doesn't fix up tags and
  a destination keeps a flat chapter list or CUE sheet, since a copy
  packaged that way may embed no chapters.

The offer also carries a cover, PDF or `.metadata.json` that only a
destination other than the primary kept, and the library's acquire
stores each one for every destination that keeps it. Clips and
bookmarks are never offered (they belong to the store account that
downloaded them), and neither is a nested chapter tree, which comes
from the store's chapter provider: a destination that keeps them gets
them only from an acquire of the library's own.

The library makes every other format and copy from the offered one. Its
acquire never encodes audio again when it's already the copy's encoding
at or under the copy's bitrate, so a store's MP3 reaches an MP3
destination as it was delivered.

1. **Offer.** The host sends `copy.offer` over the node socket with the
   title's holding id from the plan and every file of each copy: its name
   below the copy's folder, its role (`audio`, `part`, `cover`, `pdf`,
   `sidecar` and so on), its size and SHA-256, the probe of the audio
   (bitrate, lossless flag, source store and a summary of each audio
   stream: track, language, role, codec, bitrate and running time; see
   [what a stored file's row says](media.md#what-a-stored-files-row-says)), and
   for the primary audio and parts their place in playing order
   (`track`, the primary 1 and its parts 2 to n). The primary audio also
   lists the chapters the store gave for the title (`chapters`), when the
   offered audio runs as long as the audio they were timed on; the
   library uses them only when the audio embeds none, as a store's files
   kept as delivered may. A copy whose parts
   can't be numbered that way fails on the host. The library answers
   `upload.granted`. A title whose edition the library
   already holds is answered `edition_acquired`, and the host counts it as
   acquired. A copy larger in total than the library's
   `jobs.temp_quota_bytes` is answered `copy_too_large` before anything is
   kept aside, since its acquire could never hold it, and the title fails
   on the host. A granted copy reserves its size in that quota, which it
   shares with every acquire running there. An acquire needs more than its
   download while it packages, so an offer is granted only while everything
   together stays within half the quota, or when nothing else holds any of
   it. Otherwise the offer is answered `staging_full`: the host offers the
   title again every 15 seconds for up to 10 minutes, and then the title
   fails, to be retried by a later job.
2. **Send.** The host sends each file to the
   [upload endpoint](#the-upload-endpoint), in parts and resumably. The
   receiving shared node checks each file's size, digest and fence and
   keeps the files aside in `offers/<upload id>/` under its files folder
   until the commit.
3. **Commit.** The host sends the commit. The shared node starts its own
   acquire of the title with the offered files as its copy, which never
   asks the store, and answers `202 taking`. The host commits again every
   2 seconds until the answer is `200 committed` (the title is acquired)
   or `422 refused` with `copy_not_taken`. That refusal means the
   library's acquire could not take the copy, and the title fails on the
   host, to be retried by a later job. When only scratch room was short,
   the refusal is `staging_full` instead. An output that splits by chapter
   takes one MP3, Opus or FLAC file too: the acquire packages it into an
   M4B before it cuts it, as it does a store's file. If an earlier take of the
   same title (a superseded offer's) acquired it first, the commit is
   refused `edition_acquired` and the host shares the library's files, as
   it does when the offer itself is refused that way. The files kept aside
   are deleted either way.

   The take moves the staged files into its acquire, with their reserved
   room, so the copy is on the library's disk once, also when the download
   cache is on another filesystem. Offered files the acquire doesn't keep
   are deleted then. If the shared node
   restarts after that, the commit is refused `files_missing` and a later
   job sends the title again. An acquire of an offered copy that isn't done
   after 6 hours is ended: it is answered `copy_not_taken`, and the title
   fails and frees its room.

The acquire writes to the destinations reachable at the time, with their
filters. It stores each companion the host offered for every
destination that keeps it, and doesn't fetch one the host didn't offer. An offer that's aborted (its fence
lost, or the title offered again) has its files deleted by the
upload endpoint's sweep.

Once no title of the job is left, the host sends `complete`. The library
accepts it only when it finds every title of the job acquired itself,
and otherwise answers `refused` with `titles_remaining`, so the host's
word alone never ends the job. A job whose cancel was requested ends
cancelled instead.

A branch's own books reach the library the same way (see
[Branches of branches](#branches-of-branches)): every copy a branch
sends goes through the library's own acquire, which names, records and
stores the files itself.

### Who sent a copy

The library checks a copy's size, format and streams, but that the audio
is this book is the branch's word. So it records the branch, and the
person who owned it then, with every copy it takes. Another format or
another destination's copy made from it keeps the same record. The
library's own download replaces it.

Owners and Administrators see it under **Look after this book** on the
book's page: **Stored copies** lists what each destination holds and
whether the library downloaded it or a branch sent it. A Member doesn't
see it. The record stays when the branch leaves.

An offered copy never replaces one the library already stores, whoever
acquired it. When the branch sends it for a job, the take is refused with
`edition_acquired`. When it offers one of its own books, the offer is
recorded as delivered and the library keeps the copy it has, so the
branch doesn't offer the same files again.

## The upload endpoint

Every offered file, a job's or a branch's own book's, goes through the
same two routes on the shared node that received the offer. Nothing
reaches a destination from here: the files are kept aside until the
commit runs the library's own acquire on them.

1. **Send.** The host sends
   `PUT /api/node/v1/uploads/{upload_id}/files/{n}` per offered file, with
   `Authorization: Bookclerk-Upload <token>` (the token the grant sealed
   to the host's box key; only its hash is stored, and it lives one hour
   past its latest extension). The shared node checks the size and SHA-256
   as the file streams, re-checks the job's fence about once a second,
   and keeps the file in `offers/<upload id>/` under its files folder.

   A file larger than 64 MiB goes in parts, so a relay that caps
   request bodies (such as an ingress plugin's Cloudflare Worker, 100 MB
   on the Free plan) passes it. Each part is its own `PUT` of the same
   URL with `Content-Range: bytes <first>-<last>/<size>`, in order. The
   owner answers `200 partial` with the `offset` it needs next until the
   last part, which is answered like a whole file. The checks cover the
   whole file.

   An interrupted file resumes. Before sending, and after a part breaks,
   the host sends an empty `PUT` with `Content-Range: bytes */<size>`;
   the owner answers `200 partial` with the offset of the next byte it
   needs (or `received` when it has the whole file), and the host sends
   only the rest. A part that doesn't start there gets `503` with reason
   `resume` and that offset. The bytes that arrived stay in the offer's folder until the
   offer ends, so a file resumes after the owner restarts too, or after a
   long pause. The owner then reads them again while the rest arrives,
   since the digest covers the whole file. If they turn out damaged (a
   crash can lose the end of a file), it drops them and asks for the file
   from byte 0. A file small enough to send whole starts again.

   Once a request fails, the host waits up to 5 minutes for the owner to
   answer again before it gives the file up, unless its job's lease runs out first. A
   request already under way at that point may still run into its own 5-minute
   answer timeout, so giving up can take up to about 10 minutes. An owner
   that is away for longer than the lease (`jobs.lease_seconds`, 60
   seconds by default) loses the offer, and the title is offered again from its start.
2. **Commit.** The host sends `POST /api/node/v1/uploads/{upload_id}/commit`,
   which starts the library's acquire of the offered copy and answers
   `202 taking` until it ends (see [Copy offers](#copy-offers)).

A mismatch, a lost fence or a broken connection while a file is sent
whole leaves nothing kept aside. A part whose connection breaks keeps the
bytes that arrived until the file's last part or the end of the offer.

An aborted offer's files are deleted by the shared node that received
them. Each shared node sweeps its offers every 5 minutes. It aborts an
open offer whose host is gone (its job's lease ran out), and a catalog
offer the branch abandoned (its token expired with no take running), and
deletes the files of one aborted on another node. An offer stays `discarding`
until its files are deleted, so a delete that fails is tried again on
the next sweep. If the receiving node is removed from the library first,
retention drops the offer.

| Refusal | Meaning |
| --- | --- |
| `401 unauthorized` | Unknown offer, or a wrong or expired token |
| `421 misdirected` | Another shared node granted it |
| `409 lost` | The fence is gone |
| `422 refused`, reason `content_mismatch` or `size_mismatch` | The file isn't the one offered |
| `422 invalid_range` | A part's `Content-Range` isn't exactly a part of the offered file |
| `503 unavailable`, reason `resume` | A part didn't start where the file stands, or what was kept of it was damaged; send from `offset` |

Limits: 512 files per title and 8 GiB per file.

These routes sit outside the cookie and operator-auth layers, because the
sealed token is the credential. They run the transport policy first.

## Taking a copy from the library

A branch can take the files the library already holds of an edition,
instead of downloading the book from the store again. Nothing new has to
be turned on: the library answers a branch it trusts, for the person the
branch belongs to.

1. **Grant.** The branch sends `copy.grant` over the node socket, naming
   the edition by its store listing (`store`, `marketplace`,
   `product_id`) and the languages it keeps (`languages`, its
   `output.languages` as primary language codes, so `spa` and `es-MX`
   are both `es`, at most 16; empty for every language). When the
   library wrote the copy once per language (an MP3 or Opus copy of a
   book with a stream per language), it lists the recording in the first
   of those languages it holds, starting at that recording's first file;
   otherwise it lists the copy as it plays it, and the branch keeps its
   languages from that. The library answers `copy.granted` with a copy id, what
   the copy is (media type, bitrate, source store, version, as the
   [list of books in other libraries](#books-in-other-libraries) states it), the list of files with their
   sizes, and a bearer token **sealed to the branch's box key**. Only the
   token's hash is stored, and it lives one hour.
2. **Download.** The branch sends
   `GET /api/copies/v1/{copy_id}/files/{n}` per file, with
   `Authorization: Bookclerk-Copy <token>`. The library streams the file
   from its destination; nothing is staged on its disk. One `Range`
   (`bytes=a-b`, `bytes=a-` or `bytes=-n`) is honoured with `206`, so a
   broken download resumes where it stopped.

The reader writes each file to disk as it arrives and takes it only when
the answer states exactly the bytes it asked for: `200` with the size the
grant listed, or `206` from the byte it resumes at to the end of the
file. An answer with another length or range, or with a chunked body, is
refused, and what the reader already holds is kept for the next try. A
`416` on a resumed download starts that file over once. A branch linked
to several libraries sends a copy's token only to the library that
granted it.

The library sends a copy of an edition when it holds the edition's audio
and the person may see the edition: their
[patron scope](../guide/sharing.md#limit-what-a-patron-sees) shows it, or
it is on a store account of their own, and their member controls allow
**Download**. An edition outside the scope gets the same `not_found` as
one the library doesn't hold. The primary audio file comes first,
then the files stored in the same folder (parts, chapters, cover, PDF,
sidecars). File names are relative to that folder. They say what a file
is; the branch names the files its own way.

The library checks the grant again on **every** download, not only when
it hands out the token: the branch is still trusted, it still belongs to
the same person, that person may still see the edition, and the files
are still the ones the grant listed. A token outlives none of them.

### When a branch takes the copy

A branch asks for a copy when it acquires one of its **own** titles: a
book on a store account connected to the branch, found by the branch's
own scan. Before it fetches the title from the store, it asks each
library it joined, in turn, for the copy of that listing.

- **Same store: the library's copy is used.** When the library downloaded
  its copy from the same store as the branch's title, the branch
  downloads the library's whole edition and the store is not asked: the
  audio, as one file or as parts, the cover, the companion PDF when the
  branch keeps PDFs, and the store's catalog record (`.metadata.json`)
  when the branch keeps those. A branch that keeps the record
  (`save_metadata_json`) asks its own store for it when the library's copy
  has none. The account's clips and bookmarks are never taken from a
  copy: a branch that keeps them (`download_clips_bookmarks`) asks its own
  store for them once the copy is stored. Neither downloads the audio when
  the store plugin can hand back the records alone, as Audible's can, and
  the call counts as one download toward the account's daily pace. With a
  plugin that can't, a missing record makes the branch download the title,
  and that download brings the clips too; when only the clips are missing,
  they are left out. The files then go through the branch's own
  acquire like a store download: converted to the branch's output
  format, named by its templates, tagged, probed and recorded. A single
  MP3 or Opus file bound for the same format keeps its audio even when a
  metadata provider's chapters go into it. Chapters
  are read from the downloaded file in the confined media worker. A
  branch whose output re-encodes or repackages the audio checks the
  encoding first, as for a copy from another store: one the media worker
  can't decode is removed, and the branch fetches from its store.
- **Parts: in the library's playing order.** The library numbers the
  primary audio 1 and each part after it (`track`), in the order its own
  player plays them (the order the files were written in, which the
  library recorded), and the branch lays the parts end to end in that
  order, never by name. Chapters embedded in each part move to the
  part's start on the book's timeline, and a part with none becomes one
  chapter; when a part's running time can't be read, each part is one
  chapter. A copy whose parts aren't numbered 1 to n, or that lists
  chapter files beside a whole-book file, is fetched from the branch's
  store.
- **Split by chapter: MP4 audio only.** A branch whose output is split
  into chapter files takes a library's copy held as one audio file only
  when it is an M4B, M4A or MP4 file; otherwise it fetches from the
  store. Parts are stored or packaged as a store's parts are.
- **Another store: the better copy is kept.** When no library has a copy
  from the title's store but one has a copy of the same edition from a
  different store, the branch downloads from its own store first,
  probes that download and asks its libraries again (a store download
  can outlast the hour a library's answer is good for). If the library's probe says its copy is better
  (lossless beats lossy, then the higher bitrate wins), the branch
  downloads the library's copy too, probes it itself, and stores it in
  place of its own download only when its own probe agrees. Otherwise it
  keeps its own, as it does when the two don't fit in the acquire's
  scratch budget together with room to package the copy. A branch whose output re-encodes or
  repackages the audio takes only a copy the media worker reads (AAC,
  ALAC, FLAC or MP3; see [what audio it reads](media.md#what-audio-it-reads)),
  so a copy in another encoding, such as Opus, is taken only by a branch
  that keeps files as delivered. The comparison runs once, in that acquire. The stored
  file's row names the store the audio really came from, and the cover
  and companion PDF of the branch's own download are kept (the library's
  cover is used only when the store sent none).
- **Unknown store: the branch fetches its own.** A copy whose store the
  library doesn't know is never offered.
- **Any problem: the store.** If the copy doesn't arrive whole, is larger
  than the acquire's scratch budget, or holds audio the media worker
  can't read, the branch removes what it downloaded and fetches from the
  store.
- **Audio that doesn't package: the store.** The copy is checked by its
  tags before it is taken, so a copy whose tags read but whose audio
  doesn't decode fails only when the output repackages or re-encodes it.
  The branch then removes the copy and stores the copy that failed, and
  every copy after it, from the store's download: the one it already has,
  for a copy from another store that was compared with it, or else one it
  fetches now. A title is never downloaded twice in one acquire. Nothing of a copy reaches a destination before its audio is
  packaged, so no destination is left with the library's broken audio;
  copies already stored keep the library's audio, which was recorded as
  taken before anything was stored.

Only the audio, the cover, the companion PDF and the store's catalog
record are taken. The branch
writes its own sidecars (`.cue`, chapter JSON). The PDF is taken only
when companion PDFs are turned on at the branch and the library holds
one; it is the file the store gives for the edition, and the branch
stores it without opening it. The store is not asked for a PDF the
library doesn't hold, because a store's only way to a PDF is a whole
download of the title; a later acquire of the same title asks the store
for a missing PDF as it does for any title whose audio is already
stored.

The branch asks a library only while that link's **Keep copies on this
computer** setting is on and its connection is up; a library that is
offline is skipped, not waited for. A book taken this way is recorded
for that library before the branch stores any of it, so the branch never
shares it back to the library it came from (see
[Shared catalog](#shared-catalog)); a copy that can't be recorded isn't
used. The job log line
`acquired` carries `from_library=true` for such a title.

A clerk takes copies the same way, for the person its library card
belongs to. Its own acquire asks each library it holds an active card
for, after any library it joined as a branch, by sending `copy.grant` on
that card's clerk socket, with the languages it keeps as above; a library
whose socket isn't connected is skipped, and an older library that refuses
the languages is asked once more without them. The same-store rule and the fall-back to the store apply, and a
taken book is recorded for that library too. The grant's token is not
sealed (a clerk has no box key; the socket is the card's own connection,
TLS except on loopback), and each download checks that the card is still
signed in instead of a branch's trust. See
[The clerk socket](sign-in.md#the-clerk-socket).

| Refusal | Meaning |
| --- | --- |
| `error` `refused` (socket) | Not a branch this library trusts |
| `error` `not_found` (socket) | The person may not take the edition, or the library holds no copy of it. The two are not told apart. The only refusal a clerk gets besides `invalid` and `unavailable` |
| `error` `unavailable` (socket), `503 unavailable` | The library's storage can't be read right now. Try again later |
| `401 unauthorized` | Unknown copy, a wrong or expired token, or a grant that no longer holds (for a clerk: its card was signed out or expired, or its user disabled) |
| `421 misdirected` | Another library node granted it |
| `404 unknown_file` | The copy has no file `{n}` |
| `416 range_not_satisfiable` | The range starts at or past the end of the file |

Limits: 1000 files per copy and 512-byte names. A grant is dropped once
it expires.

## Node-local instances

An instance can be **local to one node**: it deploys only on that node and
the scheduler never places it. The usual case is a node's own `local`
output (its own disk), which adds to the library's outputs on that node
rather than replacing them.

```sh
bookclerk plugins instances create local --name "nas disk" --node <node_id>
bookclerk plugins deploy <instance_id> --node <node_id>
```

`POST /api/config/plugin-instances` takes the same as
`{plugin_key, display_name, node_id}`. Deploying the instance to another
node, or handing it to the scheduler (`--replicas`), is refused.

Uploads reach every destination deployed on the shared node that granted
them whose filter takes the title, node-local ones included.

## Branches of branches

A branch is a full library of its own, so its users can join their own
branches to it. The result is a tree: A ← B ← C, where B is A's branch and
C is B's.

- **One hop at a time.** A knows B as a branch owned by one of A's users.
  A has no record of C and never learns it exists. A's work runs on B
  itself and is never passed on to C. No store account, store token or
  user of B or C is ever sent to A.
- **Books flow up.** B shares its owner's books with A: those held on B
  by a store account connected there to B's Owner whose edition B has
  acquired (whichever of B's store accounts downloaded it), and (when "Include
  books from my own branches" is on) those C shared with B. B's other
  members' books stay on B, unless A requests one or A's operator turns on
  **Acquire all of this branch's members' books** (see below). Each title
  carries its store, product id, marketplace, metadata (with its ASIN,
  ISBN and kind) and file list, nothing else. One product held in two
  marketplaces (the same ASIN on Audible US and UK) is two titles, each
  shared on its own. A matches each one to the edition it already knows, as a
  store scan would, and records B as holding it, so C's books are simply
  B's books there, belonging to the A user who owns B. A title B got from
  A, or acquired for A and added to its own library, isn't sent back.
- **Files** reach A as a [copy offer](#copy-offers) of the title
  (`catalog.offer`): B lists the files its primary destination recorded
  for the edition, with their roles, playing order, sizes, digests and
  probes, sends them to A's [upload endpoint](#the-upload-endpoint), and
  commits. The offer carries the digest of the title's file list as B
  read it: A refuses it (`manifest_changed`) unless that is the list B
  last shared, so files B changed since then wait until B lists the title
  again. A takes them through its own acquire, which names and stores
  every destination's copy itself, so a file never lands under a name B
  chose. A title A's acquire can't take is recorded, and A asks for its
  files again only after a day or once B's file list for that title
  changes, not on every sync. The files of an edition A already has
  aren't sent (acquired there, or delivered by another branch), so each
  edition arrives once. If the branch that delivered an edition stops
  sharing it, its files stay on A, and another branch's title of the
  same edition counts as delivered by them. Only files a branch's offer
  left behind when it stopped sharing count this way: not files A
  acquired itself, not a job's copy, not files of a branch that was
  removed, and not files whose branch still holds the title.
  If A has no output deployed, it records
  the titles without files. If a title A already has the files of later
  moves to another edition (an Administrator pins its listing there, or
  the listing is linked again to another edition), those files belong to
  the edition it matched before: A counts the title as not delivered
  again and asks B for its files. A move while an offer is being taken
  refuses that offer (`edition_changed`), before the take writes or at its
  commit, rather than storing or counting its files as the new edition's.
  An offer A has no scratch room for right now is refused (`staging_full`),
  and a later pass offers the title again. When A gains a destination, or a
  copy there fails, A makes the missing copy of a title it took from the
  copy it stores: it never asks B or a store again.
- **Sync** runs when the branch connects, every 5 minutes, and at once
  when a setting changes. Each file a title lists carries a content
  version from B's storage (its change signature, entity tag or
  modification time), so a file B replaces under the same name and size
  is offered to A again once B lists the title again (at the latest on
  the next full pass). A title A already took keeps A's own copy: A
  records B's new files as delivered without taking them again, so the
  title isn't offered on every pass. It is incremental and resumes after a
  reconnect. A full pass (after a setting changes, and once a day) also
  withdraws titles B no longer has. If B can't list a title's files (its
  destination is briefly unreachable), the pass keeps the title and tries
  again on the next one. If the title still can't be listed after about
  an hour while B's other titles do list, B skips it, so a folder B can
  never read doesn't stop every pass from finishing, and A withdraws it
  like any title B no longer has. While nothing lists (the destination
  is down), B keeps every title, however long that lasts. A restart of B
  starts the hour again.

### Sharing settings on the branch

**Settings → Branches** on B has these settings for each library joined,
all on by default:

- **Share this branch's books with <library>.** Off: nothing new is sent,
  and A no longer counts B as holding what it got from B. Files already
  delivered stay in A's outputs. B also lists nothing in answer to A's
  catalog questions.
- **Pass on books from my own branches.** Off: B shares only books
  acquired on B itself, and C's titles are withdrawn from A on the next
  pass.
- **List my members' books to <library>.** Off: B answers A's catalog
  questions with its owner's books only (see
  [Shared catalog](#shared-catalog)).
- **Keep copies on this computer.** On: when B acquires one of its own
  titles and A already holds a copy from the same store, B takes A's copy
  instead of downloading from the store (see
  [When a branch takes the copy](#when-a-branch-takes-the-copy)). Off: B
  leaves A's copies at A and downloads its own titles from their stores.
  B still takes A's work, lists its books to A and shows A's books (see
  [Books in other libraries](#books-in-other-libraries)).

B's operator or an Owner of B may change them. An Owner sees only the
libraries, these settings and each library's job cap (see
[Sharing this computer between libraries](#sharing-this-computer-between-libraries));
joining, leaving and plugin approvals stay the operator's. Anyone else is
refused (403).

The routes are `GET /api/config/join/sharing` (→ `{libraries}`) and
`POST /api/config/join/sharing`
`{library_id, share_books, include_branches, list_members_books?, keep_copies?}`
(`list_members_books` and `keep_copies` are left as they are when absent),
which also takes the [work settings](#work-settings-on-the-branch).

### Work settings on the branch

**Settings → Branches** on B also has two work settings for each library
joined, both off by default:

- **Download for other members of <library>.** Off: B asks A only for
  work on the store accounts of the A user who owns B, its owner's own
  books (including jobs pinned to one plugin instance). On: B also takes
  work for A's other members, where A trusts B with it (an
  Administrator's or Owner's branch). A still hands B only
  work it is trusted with, so this setting never widens trust.
- **Keep copies of other members' books.** Off: a book B acquires for
  another member goes only to A's outputs. On: it is also written to B's
  own outputs, as B's owner's books always are. It only matters while the
  first setting is on.

They apply to the next job B asks for; a job already running finishes.
The same people may change them, through the same routes:
`POST /api/config/join/sharing` takes `work_for_members` and
`keep_member_copies` too, and a body that leaves one out keeps it as it is.

### Branch titles on the library

Under **Books it brings**, **Settings → Branches** on A says for each branch
what it shares (read-only, because B's operator or an Owner of B sets it), counts
of its titles, and A's **Acquire every member's books from this branch**
(see [Acquiring all of a branch's members'
books](#acquiring-all-of-a-branchs-members-books)).

When a branch stops sharing, withdraws a title or leaves, A no longer
counts it as holding those titles. Files it already delivered are kept.
When nothing else in A holds that book either, its files are marked as
from a branch that left, until the owner removes the entries with
**Remove** (or `POST /api/config/branches/titles/remove {node_id?}`). The
files themselves stay in A's outputs. A book left with no files on record
is no longer marked acquired in A either. A book a store account or another
branch in A still holds keeps its files as that book's. If the branch
shares the title again later, it is delivered again.

### Shared catalog

A library can ask its branches whether they can supply works its people
are looking at, without copying their catalogs. The answers say "available
through B", and nothing is fetched until someone asks for it.

1. **The library asks.** Each Discover candidate fetch ends with an ask,
   at most every 15 minutes per daemon: A stores one question per trusted
   branch and work (works of open wishes and Discover candidates) and
   wakes each branch. A question already waiting, or answered within a
   day, isn't asked again.
2. **The branch pulls the questions.** On the wake, when it connects, and
   every 15 minutes, B sends `catalog.questions` and gets up to 100
   questions. A question that goes unanswered for 10 minutes is sent
   again.
3. **The branch answers.** B looks each work up in its own library and
   sends `catalog.found` with the editions it holds: store, product id,
   the formats it has, and metadata. A work it can't supply is named as
   missing.
4. **The library records the answers.** Each edition becomes a listing in
   A's shared listing pool, from source `branch:<B's node id>`. A listing
   counts for two days after B last named it. A later answer that no
   longer names it expires it.
5. **Discover and search show them.** When a Discover feed or a catalog
   search page is read, each card or hit is matched to its work (the
   card's own work, or the work of a store listing A's pool holds for one
   of its store editions) and gets `available_through`: one entry per
   current listing from a trusted branch, with A's work id (what a
   request names), the branch's node id, its owner's display name, and the
   store and product id. The field is never
   stored with the ranked feed, so it is current on every read.

Questions name works by identifier only, because work ids differ between
libraries:

- A asks with the ASINs (and marketplace), ISBNs and OpenLibrary ids of its
  editions of the work. Titles and authors are never compared.
- B maps them to one of its works by a strong identifier (an ASIN or an
  OpenLibrary id), or, when none matches, by ISBNs that reach one work
  only. A question that reaches no work, or more than one, is answered as
  missing.
- A keeps an answered edition only when it lands on an edition A already
  has of the asked work. An answer can't add works or editions to A.
  An edition B names by ISBN only (and no ASIN) is kept on the one edition
  of the asked work that carries that ISBN here, which is an edition A
  named in its question. If no edition of the work carries it, or several
  do, the answer is dropped. An ISBN-only answer never goes through the
  resolver's matching, so it can't create a work or edition, and it adds
  no identifier to A's edition. If A already stores that listing on
  another edition, the answer is dropped rather than moving it.

An answer names no store account, user, or other library. A asks only
branches it still trusts whose owner has no
[reading limit](#branches-of-patrons-with-a-reading-limit), and records
answers only for questions it sent that branch.

**What B lists.** B always lists its owner's books. It never lists books on a store account linked to no one, such as one a member disconnected. It lists its members'
books too while **List my members' books to <library>** is on (the
default, set per library in the sharing settings below). A member can keep
their own books out with **Settings → Other libraries → List my books to joined
libraries** (`PUT /api/auth/profile/catalog-listing` `{"listed": false}`;
`GET` also returns `libraries`, the number of libraries B is currently a
branch of, and the app shows the setting only when it is above zero, and
`always_listed`, true for an Owner, whose books are always listed, so the
app shows that instead of the toggle). With **Share this branch's books with <library>**
off, B lists nothing to that library and answers every question as
missing.

> [!NOTE]
> Turning a listing setting off, or a member opting out, takes effect at
> B's next answer. A asks again a day after B last answered, and a listing
> stops counting two days after B last named it, so A can still show B as
> a source for up to two days.

### Requesting a book from a branch

When a work is available through a branch, any signed-in user of A can ask
for it. In the app, the title's details show **Available through Riley's
branch** with a **Request from Riley's branch** button. The API is
`POST /api/branch-requests` `{"work_id": "...", "node_id": "..."}`, where
`work_id` and `node_id` come from one of the work's `available_through`
entries; leave `node_id` out to ask the first branch that lists the work.
A clerk holding a library card for A asks through the same route with the
card, from the books only A's branches hold on its clerk pages (see
[Signing in with a library card](sign-in.md#signing-in-with-a-library-card)).

1. **A queues the request.** It becomes a `branch_request` job on A,
   pinned to B and naming the edition B listed (store, marketplace and
   product id) and the work's strong identifiers. A work no trusted branch
   currently lists is refused (404). Asking again while a request for the
   same work and branch waits returns that request (`already_queued`).
   A wakes B.
2. **B claims it.** On the wake, when it connects, and every 15 minutes,
   B sends `requests.claim` and gets up to 16 requests, each leased to B
   for 5 minutes. No other node, and no ordinary job claim, ever takes a
   request.
3. **B decides, automatically.** B accepts a request only for a book it
   still lists to A, under the same rules as its catalog answers (see
   **What B lists** above): its owner's books always, a member's while
   **List my members' books to <library>** is on and the member has not
   opted out, and nothing while **Share this branch's books with
   <library>** is off. B's listing settings are where B's
   operator draws the line; there is no per-request approval.
4. **B fetches and sends the book.** An accepted book not yet downloaded
   is queued as an ordinary acquire in B's own library, on the store
   account on B that holds it. B records the book as requested by A, so
   its catalog sync sends it to A although it is a member's book. The book
   goes up with the sync's next pass after it is downloaded, and A holds
   it through B like B's other titles.
5. **A records the answer.** B answers each request with
   `requests.finish`: accepted (the job succeeds), not listed (the job
   fails as `not_listed` and isn't retried), or failed on B (the job fails
   as `branch_failed` and is retried up to the job's attempt limit). A
   request whose work has lost every strong identifier fails as
   `work_gone`.

A request names no store account, user, or other library, and A never
learns whose copy B sent. Requests made before B stopped listing a book
are answered "not listed".

> [!NOTE]
> A book B sends because of a request keeps going to A only while B
> still lists it: turning off **Share this branch's books** or **List my
> members' books**, or the member opting out, stops it at the next sync
> pass. Files A already received stay there.

### Asking the library to download a book

A clerk lists every book on A's store accounts that the patron's
[scope](../guide/sharing.md#limit-what-a-patron-sees) shows them,
including ones A hasn't downloaded yet. For those, a patron can ask A to download the book so the
clerk can then take A's copy. The API is `POST /api/download-requests`
`{"work_id": "..."}`, where `work_id` is A's work id. A signed-in patron
of A may call it, and so may a clerk with a library card for A (see
[Signing in with a library card](sign-in.md#signing-in-with-a-library-card)).
The patron's member controls must allow **Request books** (403 otherwise).

1. **A picks the edition.** A reads the work's editions in edition id
   order and takes the first one a store account of A holds. A work A
   already has a copy of is refused (409); one no account of A holds is
   not found (404).
2. **A queues the download.** It is an ordinary `acquire` job for that
   edition, on the account that holds it, whoever's account that is. Like
   other downloads A starts on someone's behalf, it waits for the
   account's pace. Asking again while that download waits or runs returns
   it (`already_queued`).
3. **The clerk takes the copy.** Once A has the copy, the next read of
   A's books states it, and the clerk uses it like any copy A holds.

### Acquiring all of a branch's members' books

By default A receives B's owner's books, plus the books A requests. To
receive every book B lists instead, A's operator (or an Owner) turns on
**Acquire all of this branch's members' books** for B in **Settings →
Branches**. The API is `PUT /api/config/branches/members-books`
`{"node_id": "...", "acquire": true}`.

- **B still decides what it lists.** B sends a member's books only while
  **Share this branch's books with <library>** and **List my members'
  books to <library>** are on and the member has not opted out, the same
  rules as its catalog answers.
- **Only books already downloaded on B are sent.** B doesn't download
  anything for this setting. A book a member downloads later goes up with
  the next sync pass.
- **A change restarts B's sync.** B picks up the new setting within one
  sync interval (5 minutes) and starts a full pass. Turned off, the
  members' books B stops sending are withdrawn when that pass ends. Files
  A already received stay there.
- Each change is written to A's security audit log
  (`branch_members_books_set`).

### Books in other libraries

Every branch shows the books of the library it joined, whatever its
**Keep copies on this computer** setting says. That setting only decides
whether B takes A's copies of its person's books; B takes A's work and
answers A's catalog questions and requests either way.

For each library A it joined, B:

- **Reads A's books.** On every connection and every 30 minutes, B sends
  `window.books` page by page. A answers each page (`window.page`) with
  the titles on all of A's store accounts, as A's own Library page lists
  them for a member, at most 100 works per page, grouped by A's works
  with each work's identifiers. Each edition is marked `yours` when a
  store account linked to B's owner holds it, and carries `copy` when A
  already holds its audio: the file's media type, its bitrate and the
  store it came from when A has probed it, whether it is lossless, and a
  version that changes when A's file does. Each page ends with an opaque
  cursor string, which B sends back to get the next page. A answers only
  a branch it trusts, and the frame names no user, so the mark is always
  for B's own person.
- **Keeps one copy of the list per library.** B stores each page as it
  arrives, with the copy A stated for each edition. Once the last page is
  in, it drops the books A no longer named. A read cut short keeps the
  list from the last complete read. Receiving an unchanged edition updates its
  read stamp and keeps the current Library pages valid. New metadata, a changed
  work match, or a removed edition advances the browse revision. Leaving A
  clears that library's list.

For B's operator and Owners, B's **Library** page lists these books in
the same list as B's own, merged by work. Two books are the same work
when their identifiers reach the same work in B's own library, when they
share a strong identifier (an ASIN with its marketplace, or an
OpenLibrary edition or work id), or when one library groups them under
one work. An ISBN alone doesn't join two libraries' books, since one ISBN
can sit on several editions. Titles are never compared, because work ids
differ between libraries.

B resolves linked editions against its own catalog each time it reads A's
inventory. If B imports a matching work between reads, the two entries can
appear separately until B receives that edition again. While A is offline,
B keeps the placement from its last successful read.

- A book B has too stays on B's row, with an **Also in** line naming the
  other libraries, and **Yours there** when it is on the person's own
  store accounts in one of them.
- A book only other libraries hold gets a row of its own in the list's
  order, saying which libraries hold it (or "On a branch of" one), from
  which stores and in which formats, marked **Yours** when it is the
  person's own there.
- Title, author and series orders place these rows among B's own. They
  have no added or purchase time on B, so those orders put them last; the
  duration order uses their runtime. Under a search they follow B's own
  matches. While more of B's pages are to come, only the rows that sort
  before the last one loaded show, so nothing jumps as the list grows.
- The search narrows them too (`author:`, `narrator:`, `series:`,
  `title:` and `asin:` included), and so does the format filter (an
  ebook there is a PDF). The status and other filters leave them out,
  since B holds no state or filter values for them.
- When B reads any other library, **Library** in the filters shows **Every
  library** (the default), **This library**, **Other libraries**, **Yours
  in other libraries**, or one library when there are several.

The list also has the books of every library B holds a library card for
(see [Signing in with a library card](sign-in.md#signing-in-with-a-library-card)).

The route is `GET /api/config/join/window` (→ `{libraries, cards, books}`),
for B's operator or an Owner of B.

### No loops

`GET /api/node/v1/info` reports the library's ancestry: its own library id
and every library above it.

- Joining refuses a library whose ancestry contains the joining install's
  own library id (`409 join_cycle`). So neither A ← B ← A nor
  A ← B ← C ← A can be made.
- A tree holds at most 64 libraries along one path. A join that would take
  the joining install's ancestry past that is refused
  (`409 ancestry_too_deep`) when it starts and when its code is redeemed.
  Inspecting a library checks only for a loop, since the depth depends
  on whether you join as a branch or a shared branch.

A shared branch is the same point in the tree as its
library, so it adds no depth: a shared branch join to a library at the
limit is not refused.

When a library that is itself a branch has shared branches, they all read
the same link to its parent and its node keys. Only one of them dials the
parent at a time: it holds the link's dial lease (`library-link.dial:<parent
id>` in `library_leases`) and renews it every few seconds. The others try
again on the same beat and take over within 30 seconds of the holder
stopping, or at once when it stops cleanly.

## Leaving

Open **Settings → Branches → Leave this library**, or run
`bookclerk libraries leave [--library <id>]`.

1. The branch tells the library first, with a `node.leaving` frame. The
   library revokes the node's credential, drops its live status, and
   closes the socket with 4403, instead of waiting for missed heartbeats.
2. The link is marked `left` and its node keys are deleted, so this
   install can never sign as that node again.
3. The link's client stops.
4. Once it has stopped, the branch deletes that library's plugin state
   (`plugin-state/link-<32 hex>/`). A Windows ACL journal still recorded
   there is revoked first; if that is refused, the state stays and the
   delete is tried again every few seconds.

A revoked branch deletes the library's plugin state the same way.

> [!NOTE]
> If the library can't be reached within 10 seconds, the branch leaves
> anyway and says the library wasn't told. Revoke the node there
> (**Settings → Branches** or `bookclerk nodes revoke <node_id>`).

To keep a library card instead, choose **Use a library card instead**
beside the library. The branch is left only once the library hands over
the card (see
[Signing in with a library card](sign-in.md#signing-in-with-a-library-card)).

Joining again needs a new sign-in or invite. Files of books the branch
shared stay in the library, marked as from a branch that left (see
[Branch titles on the library](#branch-titles-on-the-library)).

## Not built yet

- The sharing settings and job caps are set in **Settings → Branches**
  (the operator or an Owner). There is no CLI command for them yet.
- A branch answers only from its own library, not from other libraries it
  joined.
- A branch takes a library's copy only for a title its own scan found on
  a store account connected to the branch, and only when the library's
  copy came from the same store or is better than the branch's own
  download. It doesn't take a copy that lists chapter files beside a
  whole-book file, and it doesn't compare again after the title is acquired, so a
  better copy the library gets later isn't picked up. A clerk works the
  same way.
- A clerk always takes a library's copy when it can: there is no setting
  per library card to turn it off.
- The library's name is the host of its public origin. There is no
  separate name setting.
- Uploaded objects carry content type, length and digest, but not the
  title metadata (ASIN, title, timestamps) a local acquire writes beside
  its files.
- Hosts receive jobs only. Event deliveries, and the KV, queue and EVENTS
  bindings over the node socket, aren't served to hosts. Instance
  `SECRETS` reach only a node trusted with every job.
- Pebble (ACME) doesn't run in CI.
- Store connections travel only with a sign-in join, not an invite.
- A library keeps a branch-kept account's sign-in only as fresh as the
  branch's last push: while the branch is offline, a token the branch
  refreshed is not yet there. Moving the keeper to another branch means
  disconnecting the account everywhere and adding it again.
- Adding connections later and disconnecting everywhere work only
  through links the join could bind to a person.

## Browsing linked libraries

The Library tab reads local and linked books one page at a time in the selected
sort order. In **This library**, it requests linked editions for the local
works visible on screen.

An unchanged local browse keeps its scroll position when the live connection
reconciles. A changed ordering or an expired revision starts a new first page.

A local browse revision covers the effective page size (1–200). Changing that
size requests a full page. If the index changes during a read, Bookclerk
returns the rows without a reusable revision.

Progress and personal tag filters read the caller’s current state on each
refresh. A refresh whose writes have all been superseded leaves the browse
revision in place.

For an Owner, a periodic check reads one page to verify that the linked
inventory is still current. A matching revision preserves the loaded rows,
cursor and scroll position. If the inventory changes or the server supplies
no revision, Bookclerk reads the displayed range again.

For a patron with restricted access, the local browse revision includes the
store accounts whose holdings they can see. Linking or revoking an account
replaces the page on the next refresh. If the database cannot return all
account keys in one bounded read, each refresh returns a fresh page.

## Next steps

- [Node API and the live socket](../internals/node-api.md): the
  `/api/node/v1/` routes, the node socket's handshake and frames, and the
  web app's `/api/live` socket.
- [Configuration → Branch nodes](configuration.md#branch-nodes): the
  transport modes.
- [Managing plugins](plugins.md): deploy plugins to nodes.
- [Branches](../guide/branches.md) on the Use Bookclerk shelf: joining a
  library in plain language.
