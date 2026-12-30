# Security checklist

Work through this list before a Bookclerk server can be reached from any
computer but its own. Each item links to the page that explains it.

> [!IMPORTANT]
> Found a vulnerability? Report it privately, as the
> [security policy](../../SECURITY.md) describes.

## Keys and secrets

### Wrap `master.key` with a password

`master.key` in the files directory seals every secret Bookclerk stores:
store sign-ins, the operator token and plugin secrets.

- Set `BOOKCLERK_AUTH_PASSWORD` (or `[auth].password`) so the key is
  wrapped at rest. In a container, hand it in as a mounted secret with
  `BOOKCLERK_AUTH_PASSWORD_FILE` so it stays out of the environment; under
  systemd, as a `bookclerk-auth-password` credential (see
  [Docker](operations.md#run-it)).
- On macOS, always use the file or the keychain rather than the variable: a
  plugin can read the environment of your other processes there, such as the
  shell that started Bookclerk (see
  [The macOS profile](../internals/guest-jail.md#the-macos-profile) and
  [below](#prefer-a-file-or-the-keychain-to-a-variable)).
- To wrap a key that already exists, run
  `bookclerk config master-key wrap`.
- On a machine with an OS keychain, keep the key there instead:
  `bookclerk config master-key move keychain`. `master.key` then only
  names the keychain item, so a copy of the files directory doesn't carry
  the key. The desktop window does this by default.
- On a Linux server with systemd 256 or later, seal it to the machine
  (its TPM when it has one) with `key_store = "systemd-creds"`; see
  [Running Bookclerk → Sealing the key with systemd-creds](operations.md#sealing-the-key-with-systemd-creds).
- A shared branch's PostgreSQL URL, handed over when it joins, is sealed
  with the same key and kept in the same store (see
  [Branches → What is handed over](branches.md#what-is-handed-over)).
- Each address a patron adds for their notifications, such as a webhook
  link, is sealed with the same key.

> [!WARNING]
> Back up the key together with the database: a copy of `master.key`, or
> for a key in the keychain or sealed with `systemd-creds` a recovery copy from
> `bookclerk config master-key export` or Settings → Address and safety.
> Without the key, sealed values cannot be read.

A sealed value opens only in the row it was stored in, so someone who can
write the database can't have one plugin handed another's secret. They can
still change settings, or put back an older value of the same row, so keep
the database's own credentials safe too. On PostgreSQL, give Bookclerk
[a role of its own](database.md#the-postgresql-role).

Details: [Database](database.md) and
[Configuration → Bootstrap files](configuration.md#bootstrap-files).

### Guard the operator token

The operator token is the key to the server itself.

- Show it with `bookclerk daemon token`.
- Replace it with `bookclerk daemon token rotate`.

A token you set yourself (`BOOKCLERK_OPERATOR_TOKEN`) must have at least 32
characters.

The CLI sends the token to the daemon only on loopback, straight to the
socket and never through a proxy, and only after the daemon proves that it
holds this library's key. Details:
[Operations → The CLI against a running daemon](operations.md#the-cli-against-a-running-daemon).

Once an Owner exists, the web sign-in no longer accepts the token. Owners
use elevation instead. Details:
[Operations](operations.md#daemon-bookclerkd).

### Prefer a file or the keychain to a variable

Bookclerk moves the secrets it is started with (the auth password, the
operator token, the PostgreSQL URL, sign-in client secrets and the values you
set for plugins) out of its environment before it does anything else. Other
programs of the same user, a jailed plugin on macOS included, then no longer
find them there, and neither does a program Bookclerk starts.

It can't do that for whatever started it. A shell, a wrapper script or
another program that has the variable set keeps showing it, and so do
`docker inspect` and a service definition. So use
`BOOKCLERK_AUTH_PASSWORD_FILE`, a systemd credential or the keychain for the
password, `BOOKCLERK_DATABASE_POSTGRES_URL_FILE` for the database, and leave
`BOOKCLERK_OPERATOR_TOKEN` unset so the token stays sealed in the database.

### Keep secrets off the command line

- Enter store passwords in **Accounts**.
- Set plugin secrets with `bookclerk plugins config set --secret`, which
  reads the value from stdin.
- `bookclerk config set` refuses `auth.password`, and a
  `database.postgres.url` that holds a password. Edit `config.toml`, or use
  `BOOKCLERK_AUTH_PASSWORD_FILE` for the first.

### Keep the files folder to yourself

On Linux and macOS, Bookclerk creates its files folder, `config.toml`,
recovery points and native backups so that only the user it runs as can open
them.
It leaves the permissions of folders that exist as they are. When other
users can open the files folder or read `config.toml`, `bookclerkd` logs a
warning as it starts, with the command that closes it:

```sh
chmod 700 /path/to/BookclerkFiles
chmod 600 /path/to/BookclerkFiles/config.toml
```

Logs and diagnostics reports redact every registered secret. An upload is
abandoned if a secret would remain in it. Details:
[Diagnostics](diagnostics.md#redaction--privacy).

## Network

### Put a TLS proxy in front first

By default the daemon listens on loopback only (`127.0.0.1:8787` and
`[::1]:8787`). Before you change `daemon.listen`:

1. Put a reverse proxy that terminates TLS in front of Bookclerk.
2. Set `integrations.public_origin` to the proxy's `https://` address.
   Session cookies are then `Secure`, and sign-in links use that address.
3. List the proxy in `daemon.trusted_proxies`. Otherwise Bookclerk ignores
   forwarded headers, and sign-in throttling sees only the proxy's
   address. Behind several proxies, list them all: throttling uses the
   rightmost forwarded address that isn't a listed proxy, so a client
   can't pick its own key by sending a forged `X-Forwarded-For`. IPv6
   clients are counted by their `/64` network.
4. Once everything on that host name works over HTTPS, have the proxy send
   `Strict-Transport-Security` (see
   [Always use HTTPS](operations.md#always-use-https-hsts)).

Details: [Operations → Reverse proxy](operations.md#reverse-proxy--tls).

### Reach PostgreSQL over TLS

A library database on another machine is reached over TLS, and by default
the server's certificate is checked before the password is sent.

- Leave `sslmode` out of the connection URL, or set `verify-full`.
  `sslmode=require` encrypts but accepts any certificate.
- `sslmode=disable` sends the password and the library's data unencrypted.
  Use it only on a network that nobody else is on, such as a Compose
  project's own network. Bookclerk logs a warning.
- For a server with its own certificate authority, add
  `sslrootcert=<file>`.

Details: [Database → TLS](database.md#tls).

### Branches talk over TLS

Hosts of one library talk to each other over TLS, except on loopback.
Details: [Libraries and branches](branches.md).

### Store connections a branch receives

A person who joins a branch may bring their store connections. Only stores
that declare their sign-in shareable travel, and the user must tick the
box for it on the library. The library seals the accounts' secrets to the
joining branch's own box key, so the code, the browser and any proxy on
the way never see them. The branch re-seals each secret with its own
`master.key` before it writes it. Neither side logs the values, and the
library audits what it sent, without them. Each operator can stop a
member from connecting store accounts on their server. A branch's person
can later add connections to a library over the branch's link; that bundle
is sealed to the library's per-connection box key, so it opens only on
that connection, and the library keeps it only for the user who let the
branch join. Details:
[Store connections that follow the person](branches.md#store-connections-that-follow-the-person).

### Leave the web app's policy in place

The web app is served with a Content-Security-Policy. Pages run only
Bookclerk's own scripts, load images only from Bookclerk, talk only to
Bookclerk, and can't be framed by another site. Covers, store icons and
profile pictures are downloaded by Bookclerk and served from its own
address ([How covers are served](integrations.md#how-covers-are-served)).
If your proxy adds its own `Content-Security-Policy` header, it must still
allow Bookclerk's own scripts, images and connections. A stricter header,
such as `script-src 'none'`, stops the app from loading.

### Other sites can't use Bookclerk's responses

Every response from Bookclerk, the web app, the API, covers and error pages
alike, tells browsers that it belongs to Bookclerk alone:

- Other sites can't show Bookclerk's covers, scripts or files in their pages
  (`Cross-Origin-Resource-Policy: same-origin`).
- Scripts on other sites can't read Bookclerk's answers: no response carries
  an `Access-Control-Allow-Origin` header, so browsers refuse the read.
- The app runs in its own browser process, apart from any page that opens it
  or that it opens (`Cross-Origin-Opener-Policy: same-origin` and
  `Cross-Origin-Embedder-Policy: require-corp`).
- No site can frame it (`X-Frame-Options: DENY`), and browsers keep to the
  declared content type (`X-Content-Type-Options: nosniff`).

A store's browser sign-in pages, under `/api/portal/sign-in/`, are the one
exception to the embedder policy: they load the store's own scripts and
images, so they go without `Cross-Origin-Embedder-Policy`. They run in a
sandbox with an opaque origin instead, so they can't reach your library's
cookies, storage or API. The first page of each sign-in is Bookclerk's own:
it names the plugin that runs the sign-in and whose account it connects, and
leads on to it. Never enter your Bookclerk password on the pages after it.

The pages open only for the person who started the sign-in: in the browser
where they are signed in, or in the one that opened the address their clerk or
desktop app handed over. Anyone else who gets the address sees a page that says
so, so nobody can be led into connecting their store account to somebody else.
They are never cached, and logs name them as
`/api/portal/sign-in/{token}` without the token.

The invisible picture that book emails may carry (`/m/<token>.gif`, see
[What suggestions led to](notifications.md#what-suggestions-led-to)) is the
one response other sites and mail apps may show
(`Cross-Origin-Resource-Policy: cross-origin`). It is the same picture for
every request, valid or not.

These headers bind browsers only. The CLI, other hosts of your library and
integrations that call the API from their own servers are unaffected.

> [!NOTE]
> A proxy that adds `Access-Control-Allow-Origin`, or loosens
> `Cross-Origin-Resource-Policy`, opens your library to other sites. Leave
> these headers as Bookclerk sends them.

## Sign-in

- **Ask for a second factor** on password sign-ins: **Settings → Signing in**,
  the `require_second_factor` policy. Passkeys and single sign-on are
  other strong options. Details: [Sign-in](sign-in.md).
- **Know what a lockout covers.** Failed sign-ins are limited per client
  and per account. Watch the security audit log for `sign_in_locked`: it
  means someone is guessing at an account. Details:
  [Too many failed sign-ins](sign-in.md#too-many-failed-sign-ins).
- **Give people the lowest role that works.** Only Owners and the operator
  manage sign-in options and other Administrators. See
  [Sharing with your household](../guide/sharing.md).

## Plugins and media

### Keep isolation required

Leave `plugins.isolation` and `media.isolation` at `"required"`, the
default:

- Every plugin runs in its own jail.
- Untrusted audio is decoded only by the confined media worker.
- When either helper is missing, Bookclerk refuses the work instead of
  running it unconfined.

On Linux, run kernel 6.12 or later where you can and give Bookclerk a user
of its own. Older kernels leave small gaps in the jail that
[Managing plugins](plugins.md#kernel-version-on-linux) names.

Details: [Managing plugins → Isolation modes](plugins.md#isolation-modes)
and [Media worker](media.md).

### Read what a plugin asks for

A plugin reaches only the web addresses and network ranges its approved
grant names. If it later asks for more (a new version, or a changed
manifest), it stops running until you approve it again. Details:
[Capabilities and consent](../plugins/capabilities.md).

Plugin requests identify as `bookclerk/<version> (+https://bookclerk.app)`.
A plugin that follows a store's app API can ask to send its own
`User-Agent` to that store's hosts; the consent form lists those hosts and
the plugin's reason, and you can refuse each one. See
[User-Agent](../plugins/capabilities.md#user-agent).

Install only the plugins you use, and undeploy the rest.

## Backups

Keep recovery points, and a copy of `master.key` (or a recovery copy of a
key in the keychain), somewhere other than the server. See [Backups, updates, import and export](backups.md).

A native backup holds `config.toml` with any password in it, and the whole
library when that is a SQLite file in the files folder. For a library in
PostgreSQL or in another folder, use `bookclerk db backup create --path`. Only
you can read the file Bookclerk writes; keep it that way where you copy it.

## Next steps

- [Running Bookclerk](operations.md): run the server as a service.
- [Sign-in](sign-in.md): passkeys, single sign-on and second factors.
- [Backups, updates, import and export](backups.md): recovery points.
