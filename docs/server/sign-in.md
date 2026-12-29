# Web app and sign-in reference

This page is the reference for the web app's roles, sign-in methods,
routes and screens. For a plain-language tour, see
[The web app](../guide/web-app.md).

The web app is a React single-page app (SPA) that `bookclerkd` serves. It
covers Discover, Wishlist, the library and account linking. It talks only
to Bookclerk's Rust HTTP API; TypeScript never hosts the API.

## Roles

| Role | Signs in with | Can do |
| --- | --- | --- |
| **Operator** | The operator token, until an Owner exists; then a sign-in link or Owner elevation | Everything on the server, except connect stores |
| **Owner** | Invite link, password, passkey, SSO or integration login | Administrator powers, plus elevation to operator and **Settings → Branches** for the nodes they own |
| **Administrator** | Invite link, password, passkey, SSO or integration login | Member powers, plus acquire and scan for every store account, jobs, adding users and **Settings → Branches** for the nodes they own |
| **Member** | Invite link, password, passkey, SSO or integration return visit | Discover, Wishlist, browsing the shared library, **Accounts**, scan and acquire for the store accounts linked to them (through the API), and their own **Settings → Your account**; a Member who owns a node (a branch they linked) also gets **Status** and **Settings → Branches** for the nodes they own |

### The operator

The operator runs the server. They get the full library, scan, acquire,
jobs, Discover, Wishlist, **Settings** (daemon, plugins, confinement) and
impersonation. They **cannot** connect stores, because stores belong to
people.

How the operator signs in:

- **Before an Owner exists**, paste the operator token from
  `bookclerk daemon token`.
- **After that**, the web app refuses the pasted token
  (`POST /api/auth/login` returns 403). Use the tray's
  **Copy sign-in link**, run `bookclerk login`, or sign in as an Owner and
  elevate.

The Bearer API keeps accepting the token. The sign-in link is a loopback
`GET /api/auth/tray-handoff?code=` URL with a one-time code (180 seconds by
default), never the durable token.

The desktop window follows the same rule: it is the operator only until an
Owner exists, then the patron whose session the branch keeps for it, who elevates
like anyone else (see
[the desktop window](../contributing/ui/README.md#who-the-window-is-after-setup)).
That holds for the window only: a browser that opens the desktop app's
[listen address](operations.md#listen-addresses) signs in as on any server.

### Owners and elevation

An Owner can **elevate** to operator, with an IdP step-up, a passkey or
their password. Elevated, they get **Server** and **Plugins** settings and
impersonation. Administrators can add users but cannot elevate.

The IdP must confirm that the Owner signed in just now, which GitHub and
Discord can't do; an Owner who signs in with those elevates with a passkey
or a password (see
[Elevation and sign-out](integrations.md#elevation-and-sign-out)).

Some changes need elevation because each one decides who can sign in, or
deletes something hard to rebuild. An Owner's everyday session can read
these but not change them:

- the second-factor policy (`PUT /api/auth/mfa-policy`);
- upstream sign-in providers and the public origin
  (`PUT /api/auth/oidc/config`);
- Bookclerk-as-identity-provider clients (create, update, rotate the
  secret, delete);
- removing a shared branch (`DELETE /api/config/nodes/{node_id}`).

Because the second-factor policy and the sign-in providers need elevation,
an Owner who can't elevate also can't weaken the checks that guard
elevation.

Wrong elevation passwords count toward two lockouts: the client address's,
shared with its sign-in attempts, and one for the Owner. After too many
misses, `POST /api/auth/elevate` answers `429` with a `Retry-After` header,
even from another address, until the lockout ends. A passkey or IdP step-up
still works meanwhile.

The Owner's count is the account's password lockout, which every password
re-check by a signed-in user shares: elevation, changing your password, and
the `current_password` that changes to your own sign-in ask for once a
session is more than fifteen minutes old (authenticator and passkey
changes). Misses on any of them add up, and while the account
is locked each answers `429`. A correct password clears the count. It is
apart from the counts [sign-in itself uses](#too-many-failed-sign-ins).

## Sign-in methods

### Passwords

- A new password has at least 8 characters and at most 1,024 bytes, and
  isn't only spaces. This holds wherever one is set: a claim ticket, your
  account, a reset link, or by an administrator.
- A password is used exactly as typed, spaces at either end included.
- Changing yours needs the current one. Setting a first one, on an account
  that signs in another way, needs a session less than fifteen minutes
  old: sign out and in again first.

### Passwords and second factors

**TOTP** (an authenticator app) is a second factor for password sign-in.

- When TOTP is on, a password sign-in returns
  `{ mfa: { method: "totp", challenge_id } }` instead of a session cookie.
- Passkey sign-in never asks for a TOTP code.
- Asking for a passkey sign-in answers `401` `passkey_unavailable` for a
  name nobody has, a disabled account and an account without a passkey
  alike.
- Enrolling shows a QR code, a setup key to copy, and an `otpauth://`
  **Open in authenticator app** link.

**Requiring a second factor.** Set `require_second_factor` in
**Settings → Signing in**, in `[daemon.auth]`, or with
`BOOKCLERK_DAEMON_AUTH_REQUIRE_SECOND_FACTOR`. Then:

- A password sign-in needs a TOTP code, or the user signs in with a
  passkey.
- A user with neither still gets a session, so they can enroll. The web
  app shows a blocking dialog: set up a passkey or authenticator, or log
  out and finish later.
- Logging out doesn't lock the account.

A failed password sign-in returns
`{ error: "invalid_credentials", message: "Invalid login or password." }`.
The answer, and the work done before it, are the same for a wrong password,
a name nobody has and an account without a password, so a guess does not
show who has an account. A disabled account is told so only after its right
password.

A code already used to sign in, to reset a password or to approve a shared
branch is refused; wait for the app to show the next one. The library
database remembers used codes, so no other host of the same library takes it
either.

### Too many failed sign-ins

Failed passwords and authenticator codes are counted twice, for the client
and for the account, and either count can lock sign-in for a while. Failed
passkeys, claim tickets, recovery codes and player passwords count for the
client only. A locked route answers `429` with a `Retry-After` header and
checks no password or code. When the account is what is locked, the
authenticator step also ends that sign-in: after the wait, start again with
the password.

| Count | Covers | Lockout |
| --- | --- | --- |
| Per client | Every attempt from one address: passwords, authenticator codes, passkeys, integration sign-ins. Password-reset links, claim tickets and player passwords each have a count of their own. So does asking for a reset link, where every valid request counts | `login_lockout_secs` (60 seconds) after `login_max_failures` (5) misses within `login_lockout_secs` |
| Per account | Every attempt at one account, from any address, apart for its password by login name, its password by email address, its authenticator code and the authenticator code entered to finish a password reset | The same at first, but the misses can be up to 24 hours apart. It doubles each time another `login_max_failures` misses are reached, up to an hour (or `login_lockout_secs`, if that is longer) |

- **A client** is an IPv4 address, or the `/64` network of an IPv6 address.
  Behind a proxy, list it in `daemon.trusted_proxies` (see
  [Security → Network](security.md#network)).
- **What clears a count.** An account's count clears when that step
  succeeds, or after 24 hours without a miss once its lockout is over. A
  password or code that is right on one of your own devices (below) clears
  that device's count, not the one strangers share. A passkey sign-in clears
  neither. A client's own sign-in does not clear the misses it made against
  other accounts; those end with the lockout time. The operator token is the
  exception: signing in with it, while the library has no active Owner,
  clears the client's whole count. Setting a new password for the account,
  by an administrator or from a reset link, also ends its lockouts and
  forgets the devices below until they next sign in.
- **Your own devices keep working.** A client that completed a sign-in to
  the account in the last 30 days has a count of its own, so strangers who
  guess at your account do not lock you out there. Each account remembers
  its 32 most recent clients. Someone who shares your address, such as a
  household behind one router, shares that count.
- **Other ways in.** Passkeys, single sign-on and a password-reset link
  still work while an account's password is locked. A passkey is refused
  from an address that is itself locked, until that lockout ends.
- **Names nobody has** are counted and locked like real ones, so a lockout
  does not show who has an account.
- Each lockout of a library account in the table above is written to the
  security audit log as `sign_in_locked`, with the account, the step and how
  long it lasts. Lockouts of names nobody has and of integration accounts
  are not.
- **Where counts are kept.** Per-account counts and the devices above are in
  the library database, so every host of a library, such as its
  [shared branches](branches.md#shared-branches), adds to the same count, and a
  restart keeps it. Addresses are stored only as keyed hashes. If the
  database can't count an attempt, the sign-in is refused. An attempt that a
  fault kept from being checked is taken back, up to an hour later if the
  database fails just then and the host keeps running. Per-client counts,
  and those for confirming a password or a code while signed in, are in each
  host's memory; a restart clears them.

Set both numbers in `[daemon.auth]`.

### Recovery codes

Recovery codes let a patron who lost their authenticator app and
passkeys back into their account.

- Setting up a first second factor (an authenticator app or a passkey)
  issues 10 single-use codes, shown once in the setup dialog or in
  **Settings → Your account**, with **Copy** and **Download**. A code is
  four groups of four letters and digits, such as `7K3M-Q9TB-2XWD-HF6P`.
- **Settings → Your account → Recovery codes** shows how many are left.
  **Make new codes** replaces the whole set; it asks for the password
  when the sign-in is more than fifteen minutes old.
- A code works only on a [password-reset link](notifications.md#password-reset),
  so using one also needs the patron's verified email address. It
  stands in for the authenticator code or passkey the link asks for.
  Case, spaces and hyphens do not matter, and `I`, `L` and `O` are read
  as `1`, `1` and `0`.
- A reset finished with a code uses it up and removes the account's
  authenticator app, passkeys and other codes, then signs every device
  out. The patron signs in with the new password and sets up a new
  second factor, which brings a new set of codes.
- Removing the last authenticator or passkey removes the codes too.
- Each code is stored as an Argon2id hash. Its first group names which
  code to check, so a check costs one hash. Issuing a set is recorded in
  the security audit log as `recovery_codes_issued`.

### Recovery without a second factor

A patron who lost their authenticator app, passkeys **and** recovery
codes can still get back in, from a
[password-reset link](notifications.md#password-reset):

1. On the reset page they select **Lost your recovery codes too?** (or
   **Lost your second factor?**), choose a new password and select
   **Start the recovery**. Nothing about the account changes yet.
2. The library mails a notice to the account's verified address saying a
   recovery started and when it completes, with a link that cancels it.
   The same notice, with a new link, goes out once a day while it waits.
   When the account is an Administrator's or Owner's, every other Owner
   with a verified address is told too.
3. The recovery completes when an administrator approves it, or on its
   own once the library's wait for the patron's role is over: 3 days for
   Members and 7 for Administrators and Owners by default. The wait is
   the one for the role the account had when the recovery started: if
   the account changes role meanwhile, the wait no longer completes it,
   and it waits for an approval instead.
4. Completing sets the chosen password, removes the account's
   authenticator app, passkeys and recovery codes, signs every device
   out and mails a notice. The same write records that the notice is
   owed, so a notice the library could not queue right away (for example
   while its email notifier is reinstalled) is sent by a later sweep; it
   is dropped only when account mail is turned off. The patron signs in
   and sets up a new second factor.

A recovery is cancelled, and the account left as it was, when:

- someone opens a cancel link and selects **Cancel the recovery** (the
  link needs no sign-in, works once, and the page asks for a click so a
  mail scanner that opens it cancels nothing);
- the account signs in to the web app, by any means, including an invite
  or reset link (a clerk app signing in with a library card does not
  cancel it; a sign-in that cannot cancel it fails
  rather than leave it pending);
- the password is reset with the second factor or a recovery code; or
- an administrator refuses it.

Starting a new recovery replaces the last one. A recovery whose account
was disabled, or no longer has the address it started from, verified,
cannot complete; it stays in the list until an administrator refuses it. Each start, approval,
refusal, cancellation and completion is recorded in the security audit
log (`recovery_started`, `recovery_approved`, `recovery_denied`,
`recovery_cancelled_link`, `recovery_cancelled_sign_in`,
`recovery_cancelled_reset`, `recovery_completed`), without tokens.

**Approving.** Pending recoveries show at the top of
**Settings → All patrons**. Who may approve or refuse one follows
the rules for granting roles: the operator or an elevated Owner for an
Owner, an Owner for Administrators and Members, and an Administrator
(with member management on) for Members. Nobody approves their own. An
approval or refusal applies only to the recovery you reviewed: if the
patron started a new one meanwhile, the list asks you to look again.
Whether you may act is checked against the account's role when you
approve or refuse, not when you loaded the list. Approve only once you have
confirmed it is them, for example in person or by phone.

**The wait.** The operator or an Owner sets the two waits in
**Settings → Signing in → Lost second factor**, from 0 to 90 days. A wait of 0 turns delayed self-recovery off for that role,
so a recovery then waits for an approval.

**From the command line.** The operator can list, approve and refuse
recoveries and set the waits with `bookclerk users recovery` (see the
[CLI reference](cli-reference.md)). The command line mails no notices.

### Passkeys

- **Without a username.** `POST /api/auth/passkeys/login/begin` with no
  `login` answers a challenge that lists no passkeys, so the browser offers
  the ones it holds for the library. The answer is the same whoever asks.
  `login/finish` reads the account from the user handle the passkey answers
  with, and signs in only when the passkey is stored for that account, its
  signature verifies, and the device checked the person (a PIN, a
  fingerprint or a face). Every mismatch answers the same `401`.
- **With a username.** A `login` in the body asks for that account's own
  passkeys by id. This works for every passkey, also one the browser can't
  list.
- New passkeys are asked for as discoverable ones, which the browser can
  list. One that was made before, or on a security key with no room to store
  it, may need the username.
- A passkey sign-in that fails, at either step, counts toward the client
  address's [sign-in lockout](#too-many-failed-sign-ins), and both steps
  answer `429` while it lasts. A finished sign-in does not clear the count.
- A challenge lasts five minutes and is used once. At most 256 challenges
  for no named account wait at a time. One more drops the oldest, so they
  never keep an account's own challenges out.
- Passkeys can have a name of up to 80 characters. An empty name shows as
  `Passkey`.
- The relying party is `integrations.public_origin`. Without one, it is
  the loopback origin the request came in on, and otherwise
  `http://localhost:8787`.
- Loopback IP addresses are rewritten to `localhost`, because a WebAuthn
  relying party can't be `127.0.0.1`.
- The web app gives up on a passkey prompt after 45 seconds, and skips
  passkeys in browsers without `PublicKeyCredential`, so people can fall
  back to a password.

> [!IMPORTANT]
> Open the web app at `http://localhost:…` (the tray does), not at the
> raw IP address. On a production server, set
> `integrations.public_origin`.

### Single sign-on into Bookclerk

People can sign in with Google, GitHub, Apple, Discord or a custom OpenID
Connect provider (configured in `[auth.oidc]` or **Settings → Signing in**).
Bookclerk is the client.

- The social presets ask only for a client ID and secret, and turn on
  **Link by verified email** by default. **Advanced** adds group mapping.
- A custom provider gets the full OpenID form, with linking by email off.

### Bookclerk as an identity provider

Bookclerk can also be the identity provider for other apps, such as
Audiobookshelf.

- Each client card has an on/off switch, redirect URIs, public (PKCE) or
  confidential (the secret is shown once), refresh tokens, and the
  `openid`, `profile` and `email` scopes.
- Client secrets are sealed in `encrypted_secrets` and never shown again.
- An installed player plugin, such as Audiobookshelf, adds a read-only
  client whose callbacks come from that plugin's server address. Custom
  clients stay fully editable.
- With an empty `public_origin`, Bookclerk uses the loopback origin
  (`localhost` under the tray or `cargo dev`). Saving an empty origin
  clears a pin, so loopback detection keeps working.

> [!NOTE]
> Port **13378** is Audiobookshelf's own web UI. Bookclerk listens on
> **8787** by default (`daemon.listen`).

### The sign-in screen

`GET /api/auth/signin` (public) returns
`{ operator_token, oidc, integrations }`. The screen shows username and
password first, then SSO and integration logins as buttons. The
operator-token box appears only while `operator_token` is true, that is,
while no Owner is active.

The SSO buttons use each brand's own mark, colors and wording
(**Continue with {Brand}**), and follow the app's resolved theme rather
than the OS hint alone:

| Brand | Light theme | Dark theme |
| --- | --- | --- |
| Google | 2025 gradient Super G on white `#FFFFFF`, `#747775` stroke, `#1F1F1F` Google Sans Medium | `#131314` fill, `#8E918F` stroke, `#E3E3E3` label; the G stays on a white tile |
| Apple | Black button | White button, black logo and title |
| GitHub | Invertocat on `#1F2328` | Black Invertocat on white |
| Discord | Clyde on Blurple `#5865F2` | White Clyde on black |

## Sessions and storage

| Item | Detail |
| --- | --- |
| Operator token | Sealed in `encrypted_secrets`, or set by `BOOKCLERK_OPERATOR_TOKEN` (at least 32 characters). `bookclerk daemon token` prints it |
| Sign-in link | Tray **Copy sign-in link** or `bookclerk login`: a loopback `?code=` URL, valid 180 seconds by default; the tray then removes that URL if it is still on the clipboard |
| Operator cookie | `bookclerk_operator_session` (`Path=/`), also used by elevated Owners |
| Portal cookie | `bookclerk_portal_session` (`Path=/`), the session of a first-party user |
| Library card | A clerk's session, sent as `Authorization: Bookclerk-Clerk <token>`, never as a cookie (see [Library cards](#library-cards)) |
| Patron link | A branch patron's `person_sync` session, sent the same way, good only for the patron's own state on the clerk socket (see [Patron links](#patron-links)) |
| Player card | A player app's sign-in at `/player`, sent as `Authorization: Bearer <token>` or `?token=`, made from a player password or a browser approval, never the account password (see [Player apps](player-apps.md)) |
| Config | `[daemon.auth]` |
| Preferences | Stored in the database (`user_preferences`), not `config.toml` |

### Library cards

A clerk can show a person's books from a library without joining it
as a branch. It signs in as the person and holds a **library card**: a
session token in the person's session list, not a node.

> [!NOTE]
> A clerk is another Bookclerk install that a person uses to reach a
> library. The API and the code use the same word: the built-in OAuth
> client `bookclerk-clerk`, the `Authorization: Bookclerk-Clerk` scheme,
> the `/api/clerk/` routes and the `clerk` session kind. Only OAuth's own
> parameter names, such as `client_id`, keep their standard spelling.

1. The clerk sends the browser to the library's `/oidc/authorize`
   with the built-in public client `bookclerk-clerk`, the scope
   `library:member`, an S256 code challenge, a `state`, a loopback or
   `https://` redirect URI, and a `clerk_name`.
2. The library sends the request to `/clerk/approve`, which signs the
   person in and asks "Give *name* a library card for *library*?", where *name* is the name the clerk gave itself.
   Approving needs an active user and the node API transport policy (TLS,
   except on loopback). It does not need "Let new branches join".
3. The library sends the browser back with a single-use code that lives
   60 seconds.
4. The clerk redeems the code with its verifier at
   `POST /api/clerk/v1/token` and gets
   `{ token, library_id, user, idle_secs }`. The token is shown once; the
   library keeps only its hash. Any failed redeem spends the code.

The clerk then sends `Authorization: Bookclerk-Clerk <token>`:

- It works only on the routes any library session may use: the library,
  Discover, the wishlist, the request queue, preferences, the person's
  profile and sessions, and sign-out. Every other route, administration
  included, sees no credential and refuses it, whatever the person's
  role.
- It needs TLS, except on loopback, like the node API. Otherwise the
  route answers `403 transport_insecure`, or `403
  clerk_sign_in_unavailable` where this daemon doesn't serve remote
  installs.
- It is never a cookie, and a browser's session token is never a library
  card.
- Each use keeps it signed in for another 90 days. Sign-out
  (`POST /api/clerk/v1/sign-out`, or `POST /api/auth/logout`) ends it, and so does **Revoke** in the
  person's sessions or disabling the user. When the library can't end the
  card's session, sign-out answers 503 `sign_out_failed` and the card stays
  signed in.
- It belongs to the sign-in that approved it, so it is listed and revoked
  beside that browser session, including a sign-in through an integration
  such as Audiobookshelf.

`bookclerk-clerk` codes are never redeemed at `/oidc/token`, and
`bookclerk-clerk` can't be registered as a client.

### The clerk socket

With its library card, a clerk keeps one WebSocket open to the library at
`GET /api/clerk/v1/connect`, so it hears about changes instead of polling.
It shows the library's books to the person, and is not a branch link: the
library never sends work on it.

1. The clerk connects with `Authorization: Bookclerk-Clerk <token>` and
   the subprotocol `bookclerk-clerk.v1`, over TLS except on loopback.
2. The library answers `hello` with the topics the card hears about
   (`library`, `discover` and `person`), then `changed` whenever one of
   them moves.
3. The clerk asks for the library's books a page at a time with
   `{"v":1,"type":"books","after":""}`. The library answers `books.page`
   with up to 100 works, each with its identifiers and the library's
   editions of it, and the cursor for the next page (none on the last
   page). The pages list every book on the library's store accounts, as
   its own Library page lists them for a member. Each edition is
   `{"edition": {...}, "yours": true}` when it is on a store account
   linked to the card's person; `yours` is left out otherwise.
   An edition whose audio the library already holds also carries `copy`:
   `content_type` (a media type such as `audio/mp4`), `bitrate_kbps` and
   `source_store` (the store the file came from) when the library has
   probed the file, `lossless` when true, and `version`, a short opaque
   string that changes when the library's file does. `copy` is left out
   for an edition the library has not downloaded.
   After those, the pages go on with the books only the library's
   branches hold: editions a branch it trusts listed in the last two days
   (the ones Discover and search show as available through a branch) that
   no store account of the library holds. Each such edition has
   `"availability": "reachable"`, no formats, no `copy` and never `yours`,
   and the page doesn't say which branch lists it. A branch reading the
   library's books never gets these.
   A cursor is an opaque string of up to 64 letters, digits and `-`. The
   clerk sends it back unchanged as the next `after`.
   A frame it cannot read gets `error` with code `invalid`.
4. The clerk asks for the library's copy of an edition with
   `{"v":1,"type":"copy.grant","store":"…","marketplace":"…","product_id":"…"}`,
   naming the edition by a store listing from a page (`marketplace` is
   left out for a store without marketplaces). It may add `languages`, the
   languages it keeps, best first (at most 16 codes such as `es` or
   `pt-BR`): a library that wrote the copy once per language then lists the
   recording in the first of them it holds. Without it, or when the library
   holds none of them, the copy comes as the library plays it. The library answers
   `copy.granted` with the same listing, a `copy_id`, a `token`,
   `expires_in_secs` (one hour), `copy` (as on a page) and `files`: each
   file's `name`, `role` and `size`, the primary audio first, and the
   `track` of the primary audio and each part, which is the order they
   play in (1 to n when the copy has parts). The clerk
   downloads file `n` of that list with
   `GET /api/copies/v1/{copy_id}/files/{n}` and
   `Authorization: Bookclerk-Copy <token>`; one `Range` is honoured, so a
   broken download resumes. An edition the person may not take, or one
   the library holds no copy of, gets `error` with code `not_found`; the
   two are not told apart. `unavailable` means try again later.
5. The clerk keeps the card's person's own state in step with the
   library (listening, bookmarks, finishes, reading status and dates,
   ratings, reviews, tags, follows, works left out, wishes and books held;
   see
   [State that follows the person](../adr/person-state.md)).
   `{"v":1,"type":"person.push","clerk":"…","records":[…]}` sends the
   records that changed on the clerk, up to 60 KiB of them; the library
   answers `person.applied` with how many were newer (`applied`) and how
   many it already had (`stale`), or `error` `refused` when a record
   breaks a rule. `{"v":1,"type":"person.pull","clerk":"…","cursor":0}`
   asks for the records waiting for this clerk; the library answers
   `person.records` with `records`, the `cursor` to send on the next pull
   once they are stored, and `more`. `clerk` names the clerk install (its
   library id), so each clerk of one person has its own queue. The
   library sends `changed` for `person` when the person's state may have
   changed there. A card whose clerk exchanges nothing for 30 days is let
   go on the library, and bound again when the clerk comes back; what it
   brought stays.
6. The clerk trades Discover picks for the card's person with the
   library, at most once every 30 minutes (see
   [Linked recommendations](../adr/person-state.md#linked-recommendations)).
   `{"v":1,"type":"discover.feed","clerk":"…","cards":[…]}` sends the
   clerk's own stored feed; the library answers `discover.cards` with
   the person's stored feed there (`cards`) and `refreshing` when it is
   ranking it again, or `error` `refused` when the list breaks a rule.

Answers come in the order the frames were asked.

A clerk asks for a copy when one of its own acquires wants that edition,
and takes it when the library downloaded it from the same store, or when
it is better than the clerk's own download from another store (see
[When a branch takes the copy](branches.md#when-a-branch-takes-the-copy),
which a clerk follows too). The clerk keeps the token only while the
acquire runs and keeps it out of its own logs.

The copy token is good only while the card is: the library checks on every
download that the card is still signed in and its user is not disabled,
that the person may still see the edition and that the files are the ones
it listed. Once the card is signed out, every new download request is
refused; a file already being sent is not cut off. See
[Taking a copy from the library](branches.md#taking-a-copy-from-the-library)
for the download route's answers.

> [!NOTE]
> The token is frame text on this socket, where a branch's is sealed to
> its key: a clerk has no key of its own, and the socket is the card's own
> connection, which is TLS except on loopback. Treat it like the card. The library stores only its hash
> and keeps it out of its logs.

The library checks the card again every 30 seconds, and before every page
and every copy it grants,
and closes the socket with code 4401 once the card is signed out, revoked,
expired, its user disabled, or its person must enroll a second factor (a
new socket then gets 403 `mfa_enrollment_required`). A socket the clerk
leaves silent for 60 seconds is closed, as is one that has not taken a
frame within 10 seconds. A frame from the clerk is at most 64 KiB.

How many sockets a library serves at once:

| Limit | Sockets | Answer past it |
| --- | --- | --- |
| One library card | 8 | 429 `too_many_clerk_sockets` |
| All of one patron's cards and patron links | 32 | 429 `too_many_clerk_sockets` |
| The whole library | 512 | 503 `clerk_sockets_busy` |

Both answers carry `Retry-After`. On one socket the library takes 100
frames at once and then 10 a second; a clerk that sends faster waits and
loses nothing.

### Patron links

A branch's link to its library binds one person on each side: the Owner
who joined. Any other patron of the branch links their own account on the
library with a **patron link**, so their own state follows them too
([State that follows the person](../adr/person-state.md)).

A patron link is a library card sign-in with the scope `person:sync`
instead of `library:member`:

1. On the branch, the patron opens **Settings → Other
   libraries** and picks **Link my account** beside a library the branch
   joined. The branch sends the browser to the library's `/oidc/authorize`
   with `bookclerk-clerk`, the scope `person:sync`, the branch's address
   as `clerk_name`, and the redirect `/linked-libraries/callback` on the
   branch.
2. The library's `/clerk/approve` signs the patron in there and asks
   "Link your account on *branch* to *library*?". It says what syncs
   (listening, bookmarks, finished books, reading status and dates,
   ratings, reviews, tags, follows, wishes, left-out works, which books the
   person's store accounts hold, and
   Discover picks), that whoever runs each server can
   read them, that the link can't show or copy books or change anything
   else, and how to unlink.
3. The branch redeems the code as a clerk does and seals the token
   (`encrypted_secrets`, kind `patron_card`, keyed by the library id and
   the patron's user id). The library lists it in the patron's sessions
   as **Linked account**, a session of kind `person_sync`.

A `person_sync` token:

- Opens no HTTP route, not even the routes a library card may use. It
  works only on the clerk socket, and `POST /api/clerk/v1/sign-out` ends
  it.
- On the socket, gets `hello` with only the `person` topic, and answers
  only `person.push`, `person.pull` and `discover.feed` for its own
  person. `books` and `copy.grant` get `error` with code `out_of_scope`.
- Is checked again every 30 seconds like a card, and keeps working for 90
  days after its last use.

The branch keeps one clerk socket open per linked patron, to the
library's address and pinned certificate from the branch's own link. A
patron can't link:

- a library the branch is not joined to (`409 not_linkable`);
- a library whose branch link already binds them (the list shows it as
  already following them);
- a library they are linked to already (`409 already_linked`; unlink
  first);
- an account on the library that another patron of the branch holds a
  live link to (a signed-out one gives way);
- while they are disabled.

A patron disabled on the branch exchanges nothing, but keeps what
crossed until they are active again. A link whose patron the branch's own
link comes to bind is retired, since that link now carries their state.

**Unlink** first deletes the token and, on the branch, what crossed from
the library. It then ends the link's session at the library when it can
be reached (`library_signed_out` is true only when the library confirms
it).

A session the library still holds stays in the patron's session list
there until it idles out or they sign it out. The library keeps the
patron's own state there.

A sign-out ends only the link it was meant for: a newer link made
meanwhile stays, and the branch finishes any sign-out a restart cut
short. Linking again later brings the patron's state on the library over
anew within minutes, including what an earlier link from the same branch
sent.

The link also ends when the library revokes its session (the list then
offers **Link again**), when the branch leaves the library, and when the
patron is deleted.

Routes on the branch, for the signed-in patron (the operator gets `403
user_required`):

| Route | Does |
| --- | --- |
| `GET /api/me/linked-libraries` | The libraries the branch joined, each `linked`, `signed_out`, `not_linked` or `this_branch` |
| `POST /api/me/linked-libraries/start` `{ library_id }` | Reads the library and answers the authorize URL; the verifier stays in the daemon for 10 minutes |
| `POST /api/me/linked-libraries/callback` `{ code, state, error? }` | Redeems the code; only the patron who started the link finishes it |
| `POST /api/me/linked-libraries/unlink` `{ library_id }` | Unlinks; `library_signed_out` says whether the library ended its session too |

### Signing in with a library card

On the clerk, the operator or an Owner signs this install in to a
library. The daemon, never the browser, talks to the library:

1. `POST /api/config/clerk/inspect` `{ address }` reads the library's
   `GET /api/node/v1/info` under the node API transport policy. A
   self-signed library's fingerprint comes back to confirm.
2. `POST /api/config/clerk/start` `{ address, fingerprint?, clerk_name? }`
   reads the library again, checks the confirmed fingerprint, and answers
   the authorize URL to open. The name defaults to this machine's name.
   The verifier and `state` stay in the daemon's memory for 10 minutes;
   a restart forgets them. The redirect comes back to this install's
   `/clerk/callback`.
3. `POST /api/config/clerk/callback` `{ code, state }` redeems the code
   with the verifier, checks the answer is for the library that was
   inspected, and seals the card into the database (`encrypted_secrets`,
   kind `clerk_card`). A sign-in is used once, whatever the outcome. The
   card is bound to the Owner who signed in (or, for the operator, the
   install's only active Owner): that user's own state follows the
   library's person. A card no Owner settles keeps no state in step.

Then the daemon keeps the library's clerk socket open with the card:

- It reads every page of the library's books on each connection, whenever
  the library sends `changed` for `library`, and every 30 minutes. Once the
  last page is in, it drops the books the read no longer named. A read cut
  short drops nothing.
- The books show in the **Library** list with the install's own
  (`GET /api/config/join/window`, which lists the libraries in `cards`),
  merged with the books of any library this install is a branch of (see
  [Books in other libraries](branches.md#books-in-other-libraries)). Each
  edition there carries `yours`, and the person's own are marked **Yours**.
  An edition the library has no copy of also carries `request`: the
  library's own work id (`work_id`) and where a copy would come from
  (`from`): `library` when one of the library's own store accounts holds
  it, `branch` when only one of its branches lists it.
- It exchanges the bound user's person records with the library on each
  connection, whenever the library sends `changed` for `person`, on
  every local change to that state, and every 5 minutes, at most once
  every 2 seconds.
- A lost connection is dialed again after 5 seconds, doubling up to 5
  minutes.
- When the library ends the card (close 4401, or 401 on connecting), the
  card and its books are dropped here, and the library stays listed as
  `signed_out` so the person can sign in again. Signing out, or in again
  as another person, also takes back here what the person's state
  brought from the library.

`POST /api/config/clerk/request` `{ library_id, work_id, from, node_id? }`
asks the library for a copy of a book it has none of, with `work_id` and
`from` taken from the edition's `request`. The daemon sends one of the
library's own member routes with the card, as the person's browser
session there would:

- `from` `branch`: `POST /api/branch-requests`. The library decides
  whether a branch it trusts lists the work and which branch it asks.
- `from` `library`: `POST /api/download-requests`. The library downloads
  the book on the store account that holds it (see
  [Asking the library to download a book](branches.md#asking-the-library-to-download-a-book)).
  `node_id` is refused here.

Either way the person's member controls there decide whether they may ask
(**Request books**). The daemon reads only the status of the library's
answer:

| Answer | Means |
| --- | --- |
| 200 `{ library_id }` | The library took the request. A branch request shows there with the person's other requests; a download shows in its jobs. |
| 400 `invalid_request` | The work or node id is malformed, or a node id came with `from` `library`. |
| 403 `not_allowed` | The library's member controls turn requesting books off for the person. |
| 404 `not_found` | This install holds no active card for that library. |
| 404 `not_listed` | No branch of the library lists the work now (`branch`), or none of its store accounts holds it (`library`). |
| 409 `already_there` | The library already has a copy (`library`); it shows after the next read of its books. |
| 502 `card_refused` | The library no longer accepts the card; sign in again. |
| 502 `unreachable` or `library_error` | The library couldn't be reached in 15 seconds, or answered with another error. |
| 503 `library_busy` | The library's job queue is full. |

`GET /api/config/clerk` lists the cards. `POST /api/config/clerk/sign-out`
`{ library_id }` ends the card at the library (`POST /api/clerk/v1/sign-out`
with the card) when it can be reached, then drops the card, its books
and the library from the list. The answer's `library_signed_out` says
whether the library ended its session too; when it is `false`, the
person can revoke the session from their session list there.

#### Connecting stores from a clerk

A clerk runs no store itself, so its **Accounts** page connects accounts on
the library, for the card's person. The clerk's daemon asks the library
with the card, and the library applies the same rules as on its own
**Accounts** page (including whether the person may connect accounts):

| On the clerk (operator or Owner) | On the library (library card) | Does |
| --- | --- | --- |
| `GET /api/config/clerk/stores?library_id=` | `GET /api/clerk/v1/stores` | Lists the library's stores, whether the person may connect accounts, and the person's accounts |
| `POST /api/config/clerk/stores/sign-in` `{ library_id, store, app }` | `POST /api/clerk/v1/stores/sign-in` `{ store, app }` | Starts a browser sign-in and answers the page to open |
| `POST /api/config/clerk/stores/password` `{ library_id, store, email, password }` | `POST /api/clerk/v1/stores/password` `{ store, email, password }` | Signs in to a store that takes a password; answers `204` |

A browser sign-in opens in the system browser:

1. The library answers a path under `/api/portal/sign-in/` that works once,
   within two minutes. The clerk joins it to the library's address and opens
   it. The first visit spends the path and leads on to the library's own
   page, which names the plugin, says whose account the sign-in connects, and
   has the button to it. Only that browser can open the sign-in's pages.
2. The person signs in on the store's page.
3. The library shows its own last page. When the sign-in started in the
   desktop app (`app` is `true`), that page has **Back to Bookclerk**, a
   `bookclerk://open` link that brings the app forward and carries nothing
   else.
4. The clerk asks the library every few seconds while the sign-in is open,
   so the account shows up on its **Accounts** page by itself. The library
   queues a [scan of it](stores.md#the-first-scan).

The clerk never holds a store's credentials: a password passes through its
daemon once and is not stored or logged. Its routes answer these errors:

| Answer | Means |
| --- | --- |
| 400 `invalid_request` | The store id or a field is malformed. |
| 400 `store_refused` | The store, or the library, did not accept the sign-in. |
| 403 `not_allowed` | The library's administrator does not let the person connect accounts. |
| 404 `not_found` | This install holds no active card for that library. |
| 409 `disconnected` | The account was disconnected while the sign-in finished. |
| 502 `card_refused` | The library no longer accepts the card; sign in again. |
| 502 `unreachable` or `library_error` | The library couldn't be reached, or answered with another error, such as an older library without these routes. |
| 503 `library_busy` | The library couldn't check the card just now. |

See the [ADR](../adr/store-sign-in-from-apps.md) for why the sign-in goes
through the browser.

#### Card or branch

An install that is already an active branch of a library reads
that library's books through its link, so a card for it is refused
(409 `already_joined`). These routes are for the operator or an Owner.

A card can replace a branch instead. `POST /api/config/clerk/start`
`{ from_branch, clerk_name? }` (a library id instead of `address` and
`fingerprint`) signs in to a library this install is an active branch of,
with the address and pinned certificate of the branch link. Only the
operator may, as only the operator leaves a library (403 otherwise), and
the library must still answer with the same library id (409
`origin_mismatch`), certificate (409 `fingerprint_unconfirmed`) and
[library key](branches.md#the-library-key) (409 `library_key_changed`). The
callback gets the card from the library first, then leaves the branch as
`POST /api/config/join/leave` does, then seals the card. Both run on their
own task, so a request cut short still finishes them. The answer's
`left_branch.owner_notified` says whether the library was told. If the
person doesn't approve the card, the branch stays. The sign-in remembers
which enrollment it replaces: if this install left and joined the library
again before the callback, the callback answers 409 `enrollment_changed`
and keeps the new branch.

The other way, a branch join of a library this install holds a card for
signs the card out (see
[How the sign-in works](branches.md#how-the-sign-in-works)).

In the web app this is Settings → Other libraries → **Library cards**: **Sign in
with a library card** reads the library, asks for the fingerprint and the
name, and sends the browser to the library's sign-in page. The library
sends it back to `/clerk/callback`, which posts the `code` and `state` to
`POST /api/config/clerk/callback` and removes them from the address bar.
Only a request that got no answer offers **Try again**; any answer ends
the pending sign-in. In the **Library** list, a book only other libraries
hold, and none has a copy of, has a **Request** button; one only the library's branches
hold says "On a branch of" that library. Each card in the card list has **Sign out** (**Remove** once
the library ended it), and for the operator **Make this server a branch**.
A branch in Settings → Branches has **Use a library card instead**. See
[Sign in with a library card](../guide/branches.md#sign-in-with-a-library-card).

## API endpoints

| Area | Endpoints |
| --- | --- |
| Who am I | `GET /api/auth/me` |
| First Owner | `POST /api/auth/bootstrap` (operator, once, while no Owner exists) |
| Users | `GET`/`POST /api/users`, `PATCH /api/users/{id}`, `POST /api/users/{id}/claim-ticket` (operator, Owner or Administrator) |
| Profile | `PATCH /api/auth/profile` `{ display_name?, email?, avatar_source? }`; `PUT`/`DELETE /api/auth/profile/avatar`; `GET /api/users/{id}/avatar` (any signed-in user) |
| Elevation | `POST /api/auth/elevate` `{ password }`, `DELETE /api/auth/elevate`, `GET /api/auth/oidc/elevate`, `POST /api/auth/passkeys/elevate/*` (Owner only) |
| SSO | `GET /api/auth/oidc/providers`, `/login`, `GET`/`POST /callback` |
| SSO settings | `GET`/`PUT /api/auth/oidc/config` (providers, `public_origin`, `detected_origin`, issuer URLs; Owner or operator reads, operator changes) |
| Bookclerk as IdP | `GET`/`POST /api/auth/oidc/clients`, `PUT`/`DELETE /api/auth/oidc/clients/{client_id}`, `POST /api/auth/oidc/clients/{client_id}/rotate-secret` (Owner or operator lists, operator changes) |
| Passkeys | `GET`/`POST`/`DELETE /api/auth/passkeys…` (sign-in, register, elevate) |
| TOTP | `POST /api/auth/totp/enroll/begin` and `/finish`, `GET`/`DELETE /api/auth/totp`, `POST /api/auth/totp/login` |
| Recovery codes | `GET /api/auth/recovery-codes` (`{ remaining }`), `POST /api/auth/recovery-codes` `{ current_password? }` (a new set, `{ codes }`); TOTP enrollment and passkey registration answer `recovery_codes` for a first second factor |
| Recovery | `POST /api/auth/password-reset/recovery` `{ token, password }` (starts one; `{ completes_at }`), `POST /api/auth/recovery/cancel` `{ token }` (no sign-in), `GET /api/users/recoveries?after&limit`, `POST /api/users/{id}/recovery/approve?started_at=…`, `DELETE /api/users/{id}/recovery?started_at=…` (operator, Owner or Administrator; `started_at` names the recovery reviewed, and one that started again since, or a refusal whose account changed role after its permission check, answers `409` `recovery_changed`), `GET`/`PUT /api/auth/recovery-policy` `{ member_delay_days, administrator_delay_days }` (operator or Owner) |
| Second-factor policy | `GET`/`PUT /api/auth/mfa-policy` `{ require_second_factor }` (Owner or operator reads, operator changes) |
| Preferences | `GET`/`PATCH /api/preferences`: `default_view`, `disabled_shelves`, `theme`, `taste_chart`, `library_layout`, `store_search_layout`, `discover_layout`, `show_taste_match` (subject `user:{id}`, `portal:{identity_id}` or `operator`) |
| Portal | `/api/portal/*` (Accounts, invite claims) |
| Library cards | `GET`/`POST /api/auth/clerk-consent` (the consent page, any signed-in user), `POST /api/clerk/v1/token` (the clerk redeems its code), `GET /api/clerk/v1/connect` (the clerk socket), `GET /api/clerk/v1/stores`, `POST /api/clerk/v1/stores/sign-in`, `/stores/password` (connect the person's store accounts), `POST /api/clerk/v1/sign-out` (ends the card or patron link sent) |
| Library cards (clerk side) | `GET /api/config/clerk`, `POST /api/config/clerk/inspect`, `/start`, `/callback`, `/sign-out`, `GET /api/config/clerk/stores`, `POST /api/config/clerk/stores/sign-in`, `/stores/password` (operator or Owner) |
| Patron links (branch side) | `GET /api/me/linked-libraries`, `POST /api/me/linked-libraries/start`, `/callback`, `/unlink` (the signed-in patron; see [Patron links](#patron-links)) |

`GET /api/auth/me` returns
`{ authenticated, role, default_view, can_acquire, acquires_books, plays_books, elevated, administers_nodes, impersonating?, portal?, user?, second_factor? }`:

- `role` is `operator`, `owner`, `administrator` or `member`.
- `administers_nodes` is true for the operator, an Owner or Administrator,
  and a Member who owns a node. The web app shows Status, and the nodes in
  Settings, only when it is true.
- `acquires_books` is about the library, not the caller: whether a storage
  destination runs on any live node, so there is somewhere to download a
  book to. `plays_books` is the same for the server that answers, whose
  books are the ones it can play. The web app leaves out **Acquire** or
  **Play** where they are false; a server that cannot tell answers true.
- `user` is the first-party user, when there is one.
- `default_view` comes from the caller's preferences.
- Portal users also get
  `second_factor: { required, totp, passkey_count, enrolled }`.

When the library does not answer in time to check a session or read the
user it names (a busy or still-starting server), `/api/auth/me` and the signed-in API routes
answer `503` with `Retry-After` and the slug `session_check_unavailable`,
not `401`. The request is still refused, but the web app waits and asks
again instead of showing the sign-in screen. The routes that check the
session themselves (elevation, passwords, users, sessions, passkeys, the
authenticator app, recovery codes, the profile and linked sign-in
identities) answer the same way.

> [!NOTE]
> A request that carries the operator token still goes ahead when it also
> carries a cookie that cannot be checked: the token alone is enough, so
> the request does not wait on the session.

Signing out is not held back by an operator session that cannot be checked:
the cookies are cleared either way.

**Sign out** in the web app ends every session the browser holds
(`POST /api/auth/logout`). While you impersonate someone, that includes your
own operator or elevated session, not only the impersonated one; use **Stop**
to go back to yourself without signing out.

When the library does not confirm the sign-out (it is restarting, say), the
page stays open and says that you may still be signed in.

A `401` says which sign-in the route accepts: operator-only routes ask for
the operator token, the others ask you to sign in.

## Client routes

The web app keeps the address bar in step with the screen:

| Path | Screen |
| --- | --- |
| `/` | The user's `default_view`; the address then changes to that path |
| `/discover` | Discover |
| `/library` | Library |
| `/wishlist` | Wishlist |
| `/accounts` | Accounts |
| `/settings` | Settings |
| `/invite` | Claim an invite (`?ticket=`) |
| `/verify-email` | Verify an email address from a mailed link (`?token=`; see [Account mail](notifications.md#account-mail)) |
| `/reset-password` | Choose a new password from a mailed reset link (`?token=`; see [Password reset](notifications.md#password-reset)) |
| `/cancel-recovery` | Cancel a pending recovery from the link in its notice (`?token=`; see [Recovery without a second factor](#recovery-without-a-second-factor)) |
| `/clerk/approve` | Give a clerk a library card (see [Library cards](#library-cards)) |
| `/clerk/callback` | Finish this install's library card sign-in (see [Signing in with a library card](#signing-in-with-a-library-card)) |
| `/linked-libraries/callback` | Finish a patron's link to their account on a library (see [Patron links](#patron-links)) |

`bookclerkd` serves `index.html` for these paths, so a hard refresh on
`/library` loads the app instead of a 404. Assets still come from
`ui/dist`, and unknown paths get a branded 404.

### Invite links

- Only `/invite?ticket=` claims an invite. On any other path, including
  `/discover`, the `ticket` is ignored and dropped from the address.
- **I have an invitation** on the sign-in page takes a pasted link. It uses
  only the link's `ticket`, on this library, whatever address the link names.
- A missing, invalid, expired or used ticket gets a branded **400** or
  **410** page instead of the form.
- The invite page is sent with `Cache-Control: no-store`.
- After a claim, the address becomes `/` (without the ticket), so the
  user's `default_view` applies.

## Start page

On `/`, the web app opens the user's **`default_view`**: `discover` (the
default), `wishlist`, `library` or `accounts`. A deep link such as
`/library` wins over it, and the header logo goes to the start page.

Change it with **Preferences** in the account menu, or:

```http
PATCH /api/preferences
Content-Type: application/json

{ "default_view": "library" }
```

It is stored per user (subject `user:{id}` for a linked user, `portal:{identity_id}` for an
unlinked identity, or `operator`).

## Appearance

The web app is designed in light; dark is an adaptation of the same ink,
teal, brick and parchment palette. An administrator can give the whole
library [another look](look.md); each patron's choice between light and dark
below stays their own.

- The theme is `system` (the default), `light` or `dark`.
- **System** follows `prefers-color-scheme`. It uses light unless the OS
  explicitly asks for dark.
- An explicit **Light** stays light on a dark OS.
- The sign-in screen stores the choice in `localStorage`
  (`bookclerk-theme`). After sign-in it roams with
  `PATCH /api/preferences` `{ "theme": "dark" }`.
- Branded daemon pages (invite, 404) can't read preferences, so they
  follow `prefers-color-scheme` only.

## Screens

### Discover

- Shelves that scroll sideways, with catalog search across stores and
  autocomplete. Wishlist a title from a suggestion or a card.
- Live store prices load for visible cards only, in batches. `best`
  prefers the stores the viewer has linked.
- **On the wishlist** cards show small profile pictures of the people who
  want each title.
- There is no approval or triage step.

### Wishlist

- **Ready to play**: wished books the library now holds, in the kind of
  recording wished for, that you have not started. `GET /api/wishlist` sends
  how far each such recording has come as `arrival` (its download, the
  edition to play, whether you started it), within your patron scope.
- **Your wishlist**: removing a wish removes your row and lowers or drops the
  title in the shared list.
- **Wished for by everyone**: one shared order for everyone, ranked by
  Discover taste with a strong boost for titles several people want. It is
  store-agnostic, and each row shows who wishlisted it.

### Library

The full library, in one scrolling list, for every signed-in role.
Operators also see scan and acquire. Connecting stores stays in
**Accounts**.

### Accounts

Link and revoke stores, and manage linked sign-in identities.

**Revoke** marks the account revoked (which stops its scans) and signs
it out at the store (best effort). Then one atomic batch marks it revoked
again, deletes its saved credentials and unlinks it, so the account is
never left linked without credentials or unlinked with them. Books already
in the library stay. If a step fails, the store stays listed and the page
shows the error, so **Revoke** can be tried again.

A sign-in finishes by linking the account in one atomic batch that needs
its saved credentials (an account without them is never scanned). If
another sign-in of the same store account that the operator refused took
them back first, or a revoke ran meanwhile, nothing is linked: a password
sign-in answers `409` and asks you to sign in again, and a browser
(OAuth) sign-in, which finishes after its start route answered, leaves
the store unlisted and logs why.

A browser sign-in runs in a tab of its own. When it ends, **Accounts** is
told over the [live updates](#live-updates) socket and re-reads the
connections, so the store appears (or the page says that the sign-in
ended without connecting it) with no reload. The page also asks every 5
seconds until the sign-in ends, in case an update is missed.

Linking an account also [queues one scan of
it](stores.md#the-first-scan).

For the operator or an Owner of an install that holds library cards, the
page also has a **Stores on** *library* section for each library (see
[Connecting stores from a clerk](#connecting-stores-from-a-clerk)). An
install that is only a clerk shows just those.

### Settings pages

Each page has its own address, `/settings/<page>`, and a patron's is
`/settings/patrons/<id>`. A session sees the pages it can use; the server
checks each request again.

| Address | Page | Who sees it |
| --- | --- | --- |
| `account`, `devices` | Your account, Devices and apps | Everyone |
| `notifications` | Your notifications | Every patron, for their own account |
| `linked` | Other libraries | Every patron |
| `patrons`, `rules` | All patrons, What patrons can do | Administrators, Owners, the operator |
| `channels` | Library notifications | Administrators, Owners, the operator |
| `signin` | Signing in | Owners and the operator; Administrators for mail to patrons only |
| `branches` | Branches | Owners, the operator, and patrons who own a branch |
| `getting`, `files`, `plugins`, `server`, `reports` | Getting books, Files and names, Plugins, Address and safety, Problem reports | The operator, or an elevated Owner |

### Settings → Your account (everyone)

- **Profile**: display name, email and picture. The role is shown;
  numeric user ids are not.
- **What other patrons see**: whether you show your place in books, and
  your listening. Hiding yours hides the others' from you too (see
  [Other patrons' places](playback.md#other-patrons-places) and
  [Listening stats](stats.md#who-sees-what)).
- **How you sign in**: password, named passkeys, authenticator app,
  [recovery codes](#recovery-codes) and linked identity providers.
- **Operator access** (Owners): elevation to the operator.
- **Delete my account**.

Profile edits are self-service. They and the sign-in rows are hidden or
disabled while impersonating.

**Profile pictures.** Clicking the picture offers a monogram, Gravatar
(when there is an email), SSO pictures or an upload. Automatic choice
prefers an upload, then the last SSO picture, then Gravatar
(`https://www.gravatar.com/avatar/{sha256}?d=404`), then the monogram.
Gravatar and SSO pictures are downloaded by Bookclerk and served from its
own address, so the browser never contacts Gravatar or the provider (see
[Other images](integrations.md#other-images)).

- Uploads are JPEG, PNG or WebP, saved as
  `$BOOKCLERK_FILES_DIR/avatars/{id}.{ext}`.
- `users.avatar_source` stores an explicit choice: `auto`, `monogram`,
  `gravatar`, `upload` or `sso:{id}`.

### Settings → Devices and apps (everyone)

- **Signed in**: browsers, desktop windows, library cards, linked accounts
  and player apps, each with **Sign out**. A library card shows the name its
  clerk gave itself; a desktop window shows **Desktop app on <computer>**,
  and signing it out takes effect at its next launch.
- **Player apps**: player passwords for phone and car apps, each shown
  once (see [Player apps](player-apps.md)).
- **Connected services** (when there are any): accounts elsewhere, such as a
  chat account, that a plugin knows as you, each with **Remove**; a code to
  link one, for each plugin that takes codes; and what plugins changed for
  you in the last 90 days (see
  [Plugins that act for patrons](plugins.md#plugins-that-act-for-patrons)).
- **Notifications on this device**: system alerts from this browser.

### Settings → Your notifications (patrons)

Where the library sends your notifications, such as your own Discord
webhook, and what goes to each place. See
[Notifications](notifications.md#in-the-web-app).

### Settings → Other libraries (patrons)

- **Linked to your account** (on a branch): link or unlink your own account
  on each library the branch joined (see [Patron links](#patron-links)).
- **List my books to joined libraries** (on a branch).
- **Library cards** (operator and Owners): the libraries this server is
  signed in to with a card.

### Settings → All patrons

The operator adds the first Owner. The operator, Owners and Administrators
create users with an invite link, change role and status, send a new invite, and
reset passwords. Once [account mail](notifications.md#account-mail) is set
up, a new user with an email address gets their invite by email instead of
a link, **Email an invitation** mails a new one, **Email a new one** after
**Reset password** mails the user a new link instead of copying it, and
their page shows whether their address is verified. Patrons with a
verified address can also reset a forgotten password themselves (see
[Password reset](notifications.md#password-reset)). Pending
[recoveries without a second factor](#recovery-without-a-second-factor)
show at the top with **Approve** and **Refuse**.

Choosing a patron opens their own page: role, whether they can sign in,
name and email, **Get them back in** (reset the password or make a new
invite), what they can do and see, their branches, **See the library as**
them, and deleting the account.

Who can grant which role:

- An Administrator adds Members only.
- An Owner adds Members and Administrators.
- The operator, or an elevated Owner, can grant any role.

Each row shows presence:

| Mark | Meaning |
| --- | --- |
| Dashed grey ring | Never signed in |
| Solid grey | Seen before; session expired |
| Brick (orange) | Signed in, idle |
| Teal | Active in the last 5 minutes or so |
| Logo waveform | Listening progress changed in that time, usually from a player integration |
| Brick X | Account disabled |

`users.last_seen_at` survives logout.

### Settings → What patrons can do

The library's defaults: [member
controls](../guide/sharing.md#limit-what-a-patron-may-do), [Administrator
switches](../guide/sharing.md#limit-what-an-administrator-may-do) (Owners
only), what patrons see of each other (**Between patrons**), what members
see, and collections.

### Settings → Library notifications

Channels, what goes to each, what patrons may have sent to addresses of
their own, and the newest sends. See
[Notifications](notifications.md#in-the-web-app).

### Settings → Signing in

For the operator and Owners. In order: the second-factor policy and the
recovery waits, SSO into Bookclerk, Bookclerk as an identity provider (with
copyable discovery URLs and one row per app), and
[mail to patrons](notifications.md#account-mail). Administrators see only
the mail.

### Impersonating

The operator or an elevated Owner can act as another user. A brick
banner at the top names them (`Impersonating Alex as Owner`), with
**Stop**.

- Everything done meanwhile is done as that user: a wish or a request
  belongs to them, not to the operator. A user who has never signed in
  through an integration gets a local sign-in identity when impersonation
  starts, so this holds for them too.
- A disabled user can't be impersonated.
- The Settings pages follow the impersonated role: the patron pages for
  Owners and Administrators, all of Signing in for Owners.
- The operator's pages, such as **Plugins**, stay operator-only until impersonation ends.
- Starting sets the session you were signed in with in that browser aside:
  no copy of its cookie works. It stays in your list of sessions, where
  ending it also signs out the apps you approved in it. Your other devices
  stay signed in. The desktop app keeps its own session until you sign out.
- **Stop** signs an elevated Owner back in to that session, so ending
  elevation afterwards leaves them signed in rather than signed out.
- Signing out while impersonating ends that session and its apps too.
- Impersonation ends with the operator session behind it: 15 minutes after an
  Owner elevated. A few seconds before, the web app stops it and ends the
  elevation, so the Owner is signed in as themselves again. When no tab was
  open or the computer slept, the browser is signed out, never left signed in
  as the user; the desktop app goes back to the Owner's own session.

### Several tabs

The tabs of one browser share a session. Signing in or out, impersonating
and stopping, and starting or ending elevation in one tab take effect right
away in the others that show a signed-in user: they drop what they were
showing for the previous user and ask the server who is signed in now. A
tab on the sign-in screen stays there until it is reloaded.

### Settings → the operator's pages

For the operator, or an elevated Owner:

- **Getting books**: auto-acquire and quality upgrades.
- **Files and names**: the output settings, with an example of where a
  book would be saved.
- **Address and safety**: the listen addresses, operator sign-in, isolation
  and the limits of each plugin.
- **Problem reports**: what is shared, and the reports already sent.
- **Plugins**: every plugin, on or off, each with a page of its own.

A switch or a choice is saved as soon as you make it. A text has its own
**Save**.

Turning on a plugin shows a branded consent dialog. You can widen or
narrow its grants, within the host's workerd and disk caps and its domain
allowlists. The shield beside a plugin, and **Review or change** on its
page, open the same dialog again at any time; a change applies once you
save it.

### Settings → Branches

One card for each branch, this server first: what running plugins have set
aside, what the machine uses now, the books it brings, its name and owner,
the most plugins may use, its labels, **Take no new work**, and, for a
[shared branch](branches.md#listing-and-removing) that has stopped, **Remove
it**. Then, for the operator or an elevated Owner, the libraries this server
is a branch of:

- **Join a library**: the address, the fingerprint for a self-signed
  library, then a sign-in on that library. Or choose **I have an invite**.
- **Leave this library**, or **Use a library card instead**.
- Each library plugin that asks to run here, with a deny checkbox for each
  domain and binding, a switch to deny network, **Approve** (for the
  request shown, archive included) and **Revoke**. A refused approval
  shows the daemon's reason.

For the operator and Owners, the page also has **Let new branches join**,
the address to join and the fingerprint a joining operator checks.

- Branch invites come from **Add a branch** on this page for your own, and
  on a patron's page for theirs, and are shown once.
- On a fresh install, the operator first sees a welcome screen: **Start a
  new library** or **Join a library**. The desktop app first asks
  whether the computer is a clerk, which opens **Sign in to your library**
  with a library card, or a branch, which gets those two choices. An install
  that holds a library card is no longer fresh.

See [Libraries and branches](branches.md).

## Live updates

The web app keeps one WebSocket open: `GET /api/live`, subprotocol
`bookclerk-live.v1`. It names topics whose data changed: `library`,
`jobs`, `deliveries`, `nodes`, `config`, `consents`, `libraries`,
`users`, `discover`, `playback`, `notifications`, `accounts` and `theme`. Status,
Library, Discover, Accounts, the patron and branch pages in Settings and the
notification bell re-read their data when told. When a page opens, only
what changed since it asked who is signed in is read a second time.

- The socket carries topic names and how far each has come, never data.
- It needs an exact `Origin` match and a signed-in session, and is
  scoped to the caller's role.
- While it is down, screens poll on their old timers, and the client
  reconnects with backoff from 1 to 30 seconds.
- The Vite dev server proxies it (`/api/live` with `ws: true`).

Details:
[Node API and the live socket](../internals/node-api.md#the-live-socket-apilive).

## Next steps

- [Security checklist](security.md): sign-in settings for a public
  server.
- [Managing plugins](plugins.md): turning plugins on and approving them.
- A future plugin browser is sketched in
  [Plugin registry](../plugins/registry.md). Today, plugins are managed in
  Settings and the CLI; see [Plugins](../plugins/README.md).
