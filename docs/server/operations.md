# Running Bookclerk

This page runs Bookclerk as a server: the daemon, putting it behind a TLS
proxy, systemd, Docker and logs. To try Bookclerk on your own computer
first, see [Getting started](../guide/getting-started.md).

## Daemon (`bookclerkd`)

`bookclerkd` is the long-running server. Start it with a files directory:

```sh
export BOOKCLERK_FILES_DIR=/var/lib/bookclerk
bookclerkd
```

At start, the daemon:

1. reads the bootstrap settings from `config.toml` (or `BOOKCLERK_CONFIG`);
2. opens the library database;
3. enrolls a stable host id (`node-identity.json`);
4. loads the settings the database owns: `core.events`, `core.output`,
   `core.cache` and every plugin's settings. `[library]`, `[jobs]`,
   `[media]`, `[plugins]`, `[daemon]` and the other tables still come
   from TOML.

It then runs these schedules:

- a library scan every `library.scan_interval_minutes`;
- auto-acquire, when `library.auto_acquire = true`;
- a daily check for better files, when `library.upgrade_quality = true`
  (see [Upgrading to better files](output.md#upgrading-to-better-files)).

> [!WARNING]
> Keep `library.auto_acquire = false` until you are happy with where
> files land.

Auto-acquire and other downloads the daemon starts itself follow each
store account's download pace: a daily budget, a gap between downloads
and a pause after the store throttles. A held job waits without spending
an attempt and picks up where it stopped. Change one account's pace with
`bookclerk library set-pace` or from **Accounts**; see
[Download pacing](../internals/jobs.md#download-pacing).

### Listen addresses

By default the daemon listens on **both** loopbacks:
`["127.0.0.1:8787", "[::1]:8787"]`.

- Change it with `daemon.listen` or `BOOKCLERK_DAEMON_LISTEN`.
- TOML takes a string or an array. The environment and CLI take one
  address or a comma-separated list.
- Write IPv6 in brackets: `[::1]:8787`.
- The daemon binds each address, and skips failures as long as one
  succeeds.

Changing `daemon.listen` and reloading (`POST /api/config/reload` or
SIGHUP) **rebinds without a restart**. See
[Changing settings without a restart](#changing-settings-without-a-restart).

The desktop app serves the same addresses while its computer is a branch:
one with a library of its own, or that joined another library as a branch.
The server starts with the app, or as soon as you create the first Owner or
join. Before setup, and as a clerk (only library cards), the app opens no
port. When other programs hold every address, as a running `bookclerkd`
does, the window still works and the app keeps trying.

A branch keeps running when you close the desktop app's window: use its tray
icon to open the window again, or to quit. It also starts when you sign in to
the computer, unless you turn off **Start at sign-in** in the tray. See
[A branch runs on without its window](../contributing/ui/README.md#a-branch-runs-on-without-its-window).

The tray opens `http://localhost:<port>` and leaves name resolution to the
OS. The port is the one of the `127.0.0.1` or `[::1]` bind, or else of a
wildcard bind (`0.0.0.0` / `[::]`), whatever order `daemon.listen` lists
them in.

### HTTP API

| Endpoint | Sign-in | Purpose |
| --- | --- | --- |
| `GET /health` | None | Liveness |
| `POST /api/auth/login` | None | Operator token to session cookie |
| `POST /api/auth/bootstrap` | Operator | Create the first Owner (once) |
| `POST /api/auth/elevate` | Owner, with password, passkey or OIDC step-up | A short-lived elevated operator session |
| `GET`/`POST`/`PATCH /api/users…` | Provisioner | List, create and change users; mint new claim tickets |
| `GET /api/plugins/names` | Operator or Administrator | The installed plugins' names, by plugin key, id and instance id, to show in place of them |
| `GET`/`POST /api/plugins/{id}/consent` | Operator | A plugin's grant status, or approve it (widen or narrow, within host caps) |
| `GET`/`PATCH /api/settings` | Operator | Daemon, library, plugin and confinement settings. `events.*` and `output.*` are compare-and-swap against the database (one authority per request) |
| `GET`/`PUT /api/config/domains/core.events` | Operator | The authoritative `[events]` document and revision |
| `GET`/`PUT /api/config/domains/core.output` | Operator | The authoritative shared `[output]` document and revision (`{expected_revision, document}`) |
| `GET`/`PUT /api/config/domains/core.observability` | Operator | The library's [observability](observability.md) settings and revision (`{expected_revision, settings}`) |
| `GET`/`PUT /api/auth/mfa-policy` | Owner or operator reads; operator changes | `require_second_factor`: password sign-in needs TOTP or a passkey |
| `GET /api/status` (also `/status`) | Yes | Status snapshot |
| `POST /api/library/scan` (also `/scan`) | Yes | Queue a scan. Any user may call `/api/library/scan`; a Member or an Administrator whose library-wide switch is off scans only the store accounts linked to them. The `/scan` alias stays with Administrators |
| `POST /api/library/acquire` (also `/acquire`) | Yes | Queue an acquire. Any user may call `/api/library/acquire`; a Member or an Administrator whose library-wide switch is off acquires only from the store accounts linked to them. `editions` queues editions from a work's detail. The `/acquire` alias stays with Administrators |
| `POST /api/library/convert` | Yes | Queue a convert: add a copy (`copy`, such as `{"format": "mp3", "quality": "64k-mono"}`) to stored books named by `titles` or `editions`, beside the original (see [Adding a copy to a stored book](output.md#adding-a-copy-to-a-stored-book)). Operator, Owners and Administrators only |
| `POST /api/library/fill` | Yes | Queue a fill: give each destination the stored books it lacks, copied from another destination (all of them, or `titles`, or one `account`; see [Filling a destination added later](output.md#filling-a-destination-added-later)). Operator, Owners and Administrators only |
| `GET /api/library/works` | Yes | The library's works, one row per work, paged by cursor and filterable by media kind, kind, acquire status, account, any facet, or several facets at once (`filters`); each carries its narrators, stores and the caller's place in it; `q` searches titles, people, series, store identifiers, descriptions and spoken words and, with an embedding model, what the works are about ([Library search](../internals/library-search.md)) |
| `GET /api/library/works/{id}` | Yes | One work with its editions, store listings, holdings and the caller's own state |
| `GET /api/library/works/{id}/copies` | Provisioner | The copies each destination holds of a work, with the store each was downloaded from and the branch and person who [sent it](branches.md#who-sent-a-copy) |
| `GET`/`PUT /api/library/works/{id}/tags` | Provisioner | A work's library tags, or replace the ones set in Bookclerk (sidecar tags stay); `facet=library_tag` filters the works list by one |
| `GET`/`PUT /api/library/collections` | Provisioner | The library's collections (names and storage folder prefixes), or replace them; a change re-indexes the Library, and `facet=collection` filters the works list by one |
| `PUT`/`DELETE /api/library/listings/{id}/pin` | Provisioner | Pin a store listing to the edition it sells (it moves there at once, with its holdings and offers, and later scans keep it there), or remove the pin (the listing stays where it is) |
| `POST /api/library/works/{id}/split` | Provisioner | Split a wrongly merged work: up to 256 of its expressions move, with their editions, listings and holdings, to a new work that copies its title, credits, series and each person's own state (finished, ratings, tags, reading status and dates, and review); a copied review starts with "Also post on" off, so it is not posted twice; new listings with the same title keep joining the original |
| `GET /api/library/conflicts` | Provisioner | The identifier clashes and ambiguous matches the resolver left for an Administrator, paged by cursor |
| `GET /api/library/editions/{id}/cover` | Yes | The JPEG cover written beside an acquired edition's file, when this node runs a local destination |
| `GET /api/jobs` (also `/jobs`) | Yes | The durable job list: the newest 100, older ones that still wait or run (at most 500 of each), and older failures nothing has repeated (at most 200); each with its progress, error, attempts, times, the book it is about and how to ask for it again |
| `POST /api/jobs/{id}/cancel` | Yes | Cancel pending work, or ask running work to stop |
| `/` | None | The web app, when `ui/dist` is present |

An Owner can turn off single Administrator switches (see
[Sharing](../guide/sharing.md#limit-what-an-administrator-may-do)). The
routes a switch guards, such as user changes, pins, splits and job
cancels, then answer `403` to that Administrator.

- `POST` bodies need `Content-Type: application/json`.
- Scan and acquire return `409` if one is already pending or running, and
  `429` if the queue is full.
- `GET /api/settings` returns `settings` (configured) and `effective` (the
  live auth flag and the loaded plugin ids). `GET /api/status` includes
  `auth_enabled`.
- A `PATCH /api/settings` change to `config.toml` that the daemon can't
  apply (a listen address already in use, for example) answers `500` with
  `settings_reload_failed`. The previous `config.toml` goes back in place,
  so a restart doesn't pick up the refused settings. If the file was edited
  by something else in the meantime, that edit is kept instead.

The table lists the common routes. The daemon describes every route in an
OpenAPI document, with no sign-in needed:

- `GET /api/openapi.json` is OpenAPI 3.1. Open it in a viewer such as
  [Scalar](https://scalar.com) or Swagger UI, or generate a client from it.
- `GET /api/openapi-3.0.json` is the same API restated as OpenAPI 3.0.3,
  for tools that only read 3.0. Use it for
  [request validation at the proxy](#validate-api-requests-at-the-proxy).

### Cache headers

Every response says how long a browser or a caching proxy may keep it:

| Response | `Cache-Control` |
| --- | --- |
| Web app pages | `no-cache`; `/invite`, `/verify-email` and `/reset-password`, whose addresses carry a token, are `no-store` |
| Web app files under `/assets/` (their names carry a content hash) | `public, max-age=31536000, immutable` |
| Other web app files (icons, manifest, fonts) | `no-cache` |
| Covers (`/api/covers/…`) | `private, max-age=31536000, immutable` |
| Other images (`/api/images/…`, Gravatars, store icons) | `private, max-age=3600, stale-while-revalidate=86400` |
| Store samples (`/api/samples/…`) | `private, max-age=86400` |
| API JSON, errors (HTML error pages too) and everything else | `no-store` |

Covers and other images also send an `ETag`. A browser that asks again
with `If-None-Match` gets `304 Not Modified` and no body when its copy is
current. A proxy in front of Bookclerk needs no cache rules of its own:
it may keep `/assets/` files and must not store the rest.

### The CLI against a running daemon

These commands call the daemon and send the Bearer token when auth is on:

```sh
bookclerk daemon status
bookclerk login
bookclerk daemon token rotate
bookclerk daemon jobs
bookclerk daemon scan [--account <id>]
bookclerk daemon acquire [--asin <id>] [--account <id>]
```

`bookclerk library upload`, `bookclerk ingress`, `bookclerk events`,
`bookclerk queues` and the `bookclerk libraries` commands that call the
daemon do too. `bookclerk daemon health` calls the daemon without the
token, and `bookclerk daemon token` reads the token without calling it.

The CLI keeps the token on this machine:

- It sends the token only on loopback: to the `127.0.0.1` or `[::1]` bind
  in `daemon.listen`, with that bind's own port, or else to `127.0.0.1` or
  `::1` on the port of a wildcard bind (`0.0.0.0` / `[::]`).
- When the daemon listens only on other addresses (including other
  loopback addresses such as `127.0.0.2`), these commands refuse to run
  rather than send the token over plain HTTP. Add a loopback or wildcard
  bind to use them. `bookclerk daemon health`, and every command when
  operator auth is off, still use the first listed address.
- It connects straight to the socket: `HTTP_PROXY`, `HTTPS_PROXY` and
  `ALL_PROXY` are ignored, and it does not follow redirects.
- Before each request that carries the token, it makes the daemon prove that
  it holds this library's key, so a program that took the port while the
  daemon was stopped is not sent the token. The proof is for the address
  the CLI dialled and this files directory's node: a daemon behind a
  container's port mapping or an SSH tunnel cannot give it. Run the CLI
  where the daemon runs, with the same files directory
  (`docker exec bookclerk bookclerk …`).

`bookclerk daemon token rotate` still rotates the token when it can't call
the daemon, and says the reload failed.

The tray runs inside `bookclerkd` and never sends the token anywhere.

Every command and option is in the [CLI reference](cli-reference.md).

## Operator sign-in

Operator auth is on by default (`[daemon.auth]`).

### The operator token

- The token is sealed in `encrypted_secrets`. Legacy `operator.token`
  files are imported once, then deleted.
- `BOOKCLERK_OPERATOR_TOKEN` overrides it. It must be at least 32
  characters, or the daemon and the CLI refuse to use it: anyone who can
  reach the daemon can try to guess it. `openssl rand -hex 32` makes a good
  one.
- Show the durable Bearer token with `bookclerk daemon token`, and replace
  it with `bookclerk daemon token rotate`.
- `Authorization: Bearer` API access always works.

Once an Owner exists, the web sign-in form refuses the token
(`POST /api/auth/login` returns 403). Use a sign-in link or Owner
elevation instead.

### Sign-in links

For a browser session, use the tray's **Copy sign-in link**, or run
`bookclerk login`. Either gives a one-time loopback URL:
`http://localhost:<port>/api/auth/tray-handoff?code=…`, on the port of the
loopback bind.

The link names `localhost` only while the daemon holds both `127.0.0.1` and
`::1` on that port, as it does by default. Otherwise another program could
answer at the other address, so the link names the one the daemon holds.
Passkeys don't work there; add the missing address to `daemon.listen`, or
stop the program that took it, to get `localhost` back.

Under the hood, the CLI calls `POST /api/auth/tray-handoff/prepare` with
the Bearer token, then opens `GET /api/auth/tray-handoff?code=…` with the
one-time code. The tray makes its code inside the daemon. The durable token
never appears in the URL.

The handoff is refused unless:

- the TCP peer is loopback;
- `Host` is a single, well-formed `localhost`, `127.0.0.1` or `::1`
  authority;
- there are no `X-Forwarded-*`, `Forwarded`, `Via` or `X-Real-IP`
  headers.

So a reverse proxy on the same host can't mint an operator cookie on the
public address.

More about the code:

- It is stored hashed in memory, registered for log redaction, and the
  redirect sets `Referrer-Policy: no-referrer`.
- It lasts `[daemon.auth] tray_handoff_ttl_secs`: **180** seconds by
  default, clamped to 30–900. The variable is
  `BOOKCLERK_DAEMON_AUTH_TRAY_HANDOFF_TTL_SECS`.
- The tray copies the URL for that long, then removes that exact URL from
  the clipboard if it is still there. It never copies the durable token.
- **Copy sign-in link** and **Open Bookclerk** each mint a new code, and
  invalidate any unused earlier one.
- A browser that the tray opens is a program with the link in its command
  line, which other users of a Linux computer can read. So on Linux a code
  from the tray works only in a browser of the user `bookclerkd` runs as.
  A link from `bookclerk login` works in any browser on the computer; treat
  it like a password until it is used.

Browser operator sessions are stored hashed in `operator_sessions`. They
survive a restart, and logging out revokes them on the server.

### Who can manage whom

- Administrators manage Members only.
- Owners who haven't elevated manage Members and Administrators, not
  Owners.
- The operator token and elevated Owners can assign any role, including
  Owner.
- Demoting, disabling or deleting the last active Owner is refused.
- Changing your password needs the current one. Setting your first one
  needs a session less than fifteen minutes old (from an invite or
  bootstrap it needs neither). See
  [Passwords](sign-in.md#passwords).
- An elevated session ends when its Owner is demoted, disabled, deleted
  or has their password changed.

Details: [Web app and sign-in](sign-in.md).

## Reverse proxy + TLS

To reach Bookclerk from other computers, terminate TLS at a reverse proxy
and forward to `bookclerkd` on loopback.

> [!CAUTION]
> Don't expose Bookclerk without TLS and a protected operator token.

### What the public address does

Set `integrations.public_origin` to the **external** `https://` address,
with no trailing slash. It is required off loopback. It becomes:

- the OIDC issuer for players;
- the WebAuthn relying party for passkeys;
- the base for invite links and SSO callbacks;
- the reason session cookies get the `Secure` flag.

Without it, Bookclerk accepts only a **bound loopback** `Origin` or
`Host` (matching the `daemon.listen` ports), and otherwise uses
`http://localhost:<ui-port>`. Hostile host names, unbound ports and
forwarded headers (`X-Forwarded-*`, `Forwarded`, `Via`) are never used as
the issuer. **Settings → Signing in** can set or clear the address without
editing TOML.

### Requests the proxy must allow

- `POST`, `PUT`, `PATCH` and `DELETE` requests with a session cookie need a
  matching `Origin` (or `Referer`) host, on every path: that of
  `public_origin`, or the request's own `Host` when `public_origin` is unset
  or a loopback address. The sign-in and redeem paths are exempt, and so are
  routes that never use the cookie: unsubscribe links, webhooks, player apps,
  `/oidc/token` and `/oidc/revoke`. API clients that send the Bearer token
  need no `Origin`.
- The web app's live socket (`GET /api/live`) is a WebSocket, as is the
  branch-node socket (`GET /api/node/v1/connect`) in `proxy` mode. The proxy
  must forward the upgrade.
- The live socket also needs `Origin` to equal `public_origin` exactly.
  A loopback `public_origin` also allows the daemon's other loopback
  addresses. Without a working socket, the web app falls back to polling.

### Example: nginx

```nginx
map $http_upgrade $connection_upgrade {
  default upgrade;
  ''      close;
}

server {
  listen 443 ssl http2;
  server_name bookclerk.example.com;
  # ssl_certificate …; ssl_certificate_key …;

  location / {
    proxy_pass http://127.0.0.1:8787;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $connection_upgrade;
    proxy_read_timeout 120s;   # sockets ping every 20 s
  }
}
```

```toml
[daemon]
trusted_proxies = ["127.0.0.1", "::1"]

[integrations]
public_origin = "https://bookclerk.example.com"
```

### Always use HTTPS (HSTS)

Bookclerk sends no `Strict-Transport-Security` header. The header covers
every port of the host name, including services Bookclerk knows nothing
about, so add it at the proxy once everything on that name works over
HTTPS. In the nginx example, put this in the `server` block:

```nginx
add_header Strict-Transport-Security "max-age=31536000" always;
```

Browsers then refuse plain HTTP for that name for a year after each visit.

### Validate API requests at the proxy

A proxy that validates requests against an OpenAPI schema can refuse
malformed API calls before they reach the daemon. Cloudflare API Shield's
schema validation is one; it only reads OpenAPI 3.0.

1. Download the OpenAPI 3.0 document from your daemon:

   ```console
   $ curl -o bookclerk-openapi-3.0.json https://bookclerk.example.com/api/openapi-3.0.json
   ```

2. Upload it as the schema, and scope the rule to your Bookclerk hostname.
3. Watch the violations in log-only mode before you block anything.

> [!NOTE]
> Download the document again after each Bookclerk upgrade, since routes
> and fields change between versions. Validators check request bodies only
> up to a size limit, and file uploads (`application/octet-stream`,
> `image/*`) are not validated at all.

### Trusted proxies

List your proxies in `daemon.trusted_proxies` (IP addresses or CIDRs).
Only then does sign-in throttling honor `X-Forwarded-For` (or RFC 7239
`Forwarded` when `X-Forwarded-For` is absent); an empty list means the
direct TCP peer is always used.

Each proxy appends the address it received the request from, so a client
can put anything it likes at the left of the header. Bookclerk reads the
addresses from the right, skips every one that is a trusted proxy, and
uses the first one that isn't. List every proxy in the chain (for
example both a CDN's ranges and your own nginx), or the throttle keys on
the innermost proxy you left out. If a hop it has to read isn't an IP
address, Bookclerk uses the direct peer instead.

The tray's operator handoff ignores this list. **Open Bookclerk** always
talks to `http://localhost:<listen-port>` directly. So browse the proxied
host name as a user, and use localhost or Owner elevation for operator
work.

## Changing settings without a restart

Reload with `POST /api/config/reload` or SIGHUP. The daemon reads the
shared configuration from the active library. It publishes operator auth
**before** rebinding any listener so a public listener starts with the
updated middleware.

| Setting | On reload |
| --- | --- |
| `daemon.listen` | Rebinds the listeners, after the auth swap. Free ports are bound first, and a failed rebind rolls back to the last good bind |
| `daemon.auth.*`, operator token | Rebuilds `OperatorAuthState`. Database sessions stay; the old token works for about 60 seconds after a rotation or reload |
| `sources.*`, `integrations.*` | Rebuilds the registries; integration watchers stop and start again |
| `database.plugin` and its connection settings | Reload refuses a change that would replace the active library connection. To move the library, follow [Switch backends](database.md#switch-backends) |
| `[media]` | Swaps the media worker pool |
| `[events]`, `[output]` | Compare-and-swap in the database (`core.events`, `core.output`). A reload overlays the committed revision and never copies TOML back over it. Each committed write wakes every node through its `node.<node_id>` queue, with a 60-second backstop for a missed wakeup |

## Branch nodes

A Bookclerk install can join another library as a branch node, and run its
scans and acquires. The web app calls this a **branch**. The full guide
is [Libraries and branches](branches.md).

In the web app, join from **Settings → Branches → Join a library** (or the
first-start welcome screen), with a sign-in on the library. The
connection starts without a restart.

On the command line:

| Task | Command |
| --- | --- |
| Join, signing in through a browser | `bookclerk libraries join --url https://owner.example` |
| Join with a branch invite | `bookclerk libraries join` (paste the invite, or pipe it on stdin) |
| See what the library asks to run here | `bookclerk libraries consents` |
| Approve a request | `bookclerk libraries approve <plugin_key> --request <digest> [--deny-domain …] [--deny-binding …] [--deny-own-user-agent …]` |
| Revoke an approval | `bookclerk libraries revoke <plugin_key>` |
| Leave | `bookclerk libraries leave` (tells the library, which revokes the node, then deletes the node keys) |

What a host needs:

- `bookclerk-workerd` and the pinned `workerd` beside the daemon, like any
  plugin host;
- outbound HTTPS to the library's `public_origin`.

A host keeps its own database and `master.key`, and never sees the
library's. On the library, `bookclerk nodes list` shows the host
(`kind = branch`) with its heartbeats, and `bookclerk nodes revoke
<node_id>` disconnects it for good.

## systemd

[Install, update and remove](install.md) has every system's steps in short; this
section explains the service.

On Debian and Ubuntu, a package sets up the service for you. On other
distributions, set it up [by hand](#set-up-the-service-by-hand).

### Install the server package

The `bookclerk-server` package needs no screen. It runs on Ubuntu 24.04,
Debian 13 and later.

1. Get the package: `bookclerk-server_<version>_amd64.deb` from a release, or
   build it with `cargo package-server` (see
   [Server package](../contributing/packaging.md#server-package)).
2. Install it. The service starts at once and starts again with the computer:

   ```sh
   sudo apt install ./bookclerk-server_<version>_amd64.deb
   ```

3. Print a sign-in link:

   ```sh
   sudo bookclerk login
   ```

4. Open the link in a browser that reaches the server's `localhost:8787`.
   From another computer, open an SSH tunnel first:

   ```sh
   ssh -L 8787:localhost:8787 <server>
   ```

5. Choose **Start a new library** or **Join a library**. A computer without
   a screen is always a branch: it has a library of its own or joins one
   (see [Libraries and branches](branches.md)).

The server answers on this computer only. To reach it from others, see
[Listen addresses](#listen-addresses) and
[Reverse proxy + TLS](#reverse-proxy--tls).

- The library, its settings and its key are in `/var/lib/bookclerk`, and stay
  there when you remove the package.
- `sudo bookclerk <command>` works on that library, as the `bookclerk` user.
  A file it reads or writes must be one that user can reach.
  While the service runs, the command also gets the credentials its unit
  loads, such as the [auth password](#keeping-the-auth-password-off-disk).
  With the service stopped, name the password's file:
  `sudo BOOKCLERK_AUTH_PASSWORD_FILE=<file> bookclerk <command>`.
- To work on another library with the same command, name it with
  `BOOKCLERK_FILES_DIR` or `--bookclerk-files`. The command then runs as you,
  without `sudo`. Naming `/var/lib/bookclerk` itself still runs it as the
  `bookclerk` user, so the service can read what it writes. For a plugin's
  own command, put the option first
  (`bookclerk --bookclerk-files <folder> plugins <plugin> …`), since options
  after the plugin's name go to the plugin.
- To change the service, use `sudo systemctl edit bookclerkd`. Your changes
  survive upgrades.

### Set up the service by hand

The unit the package installs is in
[`packaging/systemd/bookclerkd.service`](../../packaging/systemd/bookclerkd.service).

1. Copy everything in a [platform archive](install.md#platform-archive), or in
   the bundle `cargo package-platform` makes, to `/usr/lib/bookclerk`.
2. Create the `bookclerk` system user and group, and install the unit in
   `/etc/systemd/system`. It creates `/var/lib/bookclerk` itself.
3. Enable and start the service:

   ```sh
   sudo systemctl enable --now bookclerkd
   ```

> [!IMPORTANT]
> `bookclerkd` looks for its helpers beside itself. By default it refuses
> media work, and won't load an external plugin, rather than run either
> unconfined.

What the unit sets:

- `Environment=BOOKCLERK_FILES_DIR=/var/lib/bookclerk`
- `ProtectSystem=strict` with `StateDirectory=bookclerk`, so the service
  writes only under `/var/lib/bookclerk`, a folder other users can't open
- `ProtectHome=true`, so it can't read home folders
- No capabilities, no hardware devices, no kernel settings, modules, logs or
  clock, and only Unix, IPv4, IPv6 and netlink sockets

To listen on a port below 1024, prefer a [reverse proxy](#reverse-proxy--tls).
Otherwise give the service that one capability back with `sudo systemctl edit
bookclerkd`:

```ini
[Service]
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
AmbientCapabilities=CAP_NET_BIND_SERVICE
```

The unit sets no `UMask=`. Bookclerk itself makes its configuration, keys
and backups readable by its own user only, and leaves your books readable by
other programs, as the system's default does. A `config.toml` you made keeps
the permissions you gave it, so close it with `chmod 600` if other users can
read it; `bookclerkd` warns about that when it starts. The default books folder is
inside `/var/lib/bookclerk`, though, which other users can't enter. To share
books with a media server, [keep them outside it](#books-outside-the-files-directory).

Give `master.key` a password with `BOOKCLERK_AUTH_PASSWORD`,
`BOOKCLERK_AUTH_PASSWORD_FILE` or a systemd credential (see
[Keeping the auth password off disk](#keeping-the-auth-password-off-disk)),
or `[auth].password`, kept outside the files directory. To wrap an
existing BCK1 key later, run `bookclerk config master-key wrap`, or
reload `bookclerkd` after setting the password (SIGHUP or
`POST /api/config/reload`).

### Sealing the key with systemd-creds

A service like this has no OS keychain (no login session, no Secret
Service). On systemd 256 or later, `bookclerkd` can seal the key with
`systemd-creds` instead, to the machine's TPM2 when it has one and to the
host key otherwise:

1. Save a recovery copy first. A sealed key only opens on this machine:

   ```sh
   sudo -u bookclerk bookclerk config master-key export --out /root/bookclerk-recovery.bck
   ```

2. Set the store in `config.toml`:

   ```toml
   [auth]
   key_store = "systemd-creds"
   ```

3. Restart the service:

   ```sh
   sudo systemctl restart bookclerkd
   ```

On start, `bookclerkd` runs `systemd-creds --user encrypt` as its own
user, writes the sealed key beside `master.key` as
`master-key-<id>.cred`, reads it back, and only then replaces
`master.key` with a pointer (`BCK4`). `bookclerk config master-key
status` shows `store=systemd-creds`. To move it now instead, with the
service stopped, run `bookclerk config master-key move systemd-creds`.

> [!NOTE]
> If sealing fails for any reason (an older systemd, no access to the
> credential service), the key stays in `master.key`, wrapped with the
> auth password when one is set, and `bookclerkd` logs a warning and
> starts. Once the key is sealed, a credential that no longer opens (a
> replaced TPM or motherboard, a reinstalled system) stops `bookclerkd`
> from starting rather than making a new key. Restore it with `bookclerk
> config master-key import --from <recovery copy>` after moving the old
> `master.key` away.

### Sealing the key yourself

On an older systemd, or to keep the credential in the system credential
store, seal the key yourself and let the unit hand it to `bookclerkd`:

1. With the service stopped, pipe the key into `systemd-creds`. The
   command writes the key exactly as stored (wrapped with the auth
   password when one is set) and refuses to write to a terminal:

   ```sh
   sudo -u bookclerk bookclerk config master-key credential \
     | sudo systemd-creds encrypt --name=bookclerk-master-key - /etc/credstore.encrypted/bookclerk-master-key
   ```

2. Load it in the unit:

   ```ini
   LoadCredentialEncrypted=bookclerk-master-key
   ```

3. Set `key_store = "systemd-creds"` under `[auth]` and start the service.

On start, `bookclerkd` finds the same key in
`$CREDENTIALS_DIRECTORY/bookclerk-master-key`, adopts it without sealing
a copy of its own, and replaces `master.key` with a pointer. From then on
the key is only in that credential: keep the unit line and the
credential file, and keep the recovery copy.

### Keeping the auth password off disk

Without `systemd-creds`, the key stays in the password-wrapped file. Keep
the password itself off disk with an encrypted systemd credential, which
a TPM can seal to the machine:

```sh
systemd-creds encrypt --name=bookclerk-auth-password - /etc/credstore.encrypted/bookclerk-auth-password
```

Then load it in the unit:

```ini
LoadCredentialEncrypted=bookclerk-auth-password
```

`bookclerkd` and the CLI read `$CREDENTIALS_DIRECTORY/bookclerk-auth-password`
themselves when `BOOKCLERK_AUTH_PASSWORD` and
`BOOKCLERK_AUTH_PASSWORD_FILE` are unset. A credential that is present
but empty or unreadable stops them from starting, so a fresh key is never
minted unwrapped by mistake.

### Books outside the files directory

A media server that runs as another user can't open the files directory, so
give it books in a folder of their own:

1. Create the folder for the service's user:

   ```sh
   sudo install -d -o bookclerk -g bookclerk -m 0755 /srv/audiobooks
   ```

2. Let the service write there, with `sudo systemctl edit bookclerkd`:

   ```ini
   [Service]
   ReadWritePaths=/srv/audiobooks
   ```

3. Set it as the books root while the service runs, so that the command can
   use the service's credentials, then stop the service:

   ```sh
   sudo bookclerk plugins config set local root /srv/audiobooks
   sudo systemctl stop bookclerkd
   ```

4. If the library already has books, copy them there. Changing the root does
   not move them:

   ```sh
   sudo cp -a /var/lib/bookclerk/Audiobooks/. /srv/audiobooks/
   sudo chmod -R go+rX /srv/audiobooks
   ```

   Delete the old folder once the books open from the new one.

5. Start the service:

   ```sh
   sudo systemctl start bookclerkd
   ```

## Docker

The Dockerfile is
[`packaging/docker/Dockerfile`](../../packaging/docker/Dockerfile). Build
it from the repository root:

```sh
docker build -f packaging/docker/Dockerfile -t bookclerkd .
```

The image holds the same bundle as a platform release
(`cargo package-platform`), under `/opt/bookclerk`: `bookclerk`,
`bookclerkd`, `bookclerk-media-worker`, `bookclerk-jail`,
`bookclerk-workerd`, the pinned `workerd`, the web app, and the `sqlite`,
`local`, `embedder`, `media_download` and `metadata_files` platform plugins
in `/opt/bookclerk/plugins/`. `LICENSE` and `THIRD-PARTY-NOTICES.txt` there
give the license of Bookclerk and of the software it bundles; Debian's own
packages keep theirs in `/usr/share/doc/`. Two bills of materials in CycloneDX
form list the software for tools that look for known vulnerabilities:
`SBOM.cdx.json` what Bookclerk was built from, and `SBOM-system.cdx.json` the
Debian packages.

### Published images

Prebuilt images are published to the GitHub Container Registry for `amd64`
and `arm64`:

```sh
docker pull ghcr.io/bookclerk/bookclerk:edge
```

Until the first release, only `edge` (the newest build from `main`) and
`sha-<commit>` tags exist. Releases add `<version>`, `<major>.<minor>`,
`<major>` and `latest`. Pin the digest in production
(`ghcr.io/bookclerk/bookclerk@sha256:…`), and check where an image was
built before running it:

```sh
gh attestation verify oci://ghcr.io/bookclerk/bookclerk:edge --owner bookclerk
```

### Run it

Hand the auth password to the container as a file, not an environment
variable. Anyone who can run `docker inspect` sees a variable's value, and
so does anyone in the container who can read `/proc/<pid>/environ` of a
process other than Bookclerk's own, such as an init program (`--init`) or a
`docker exec` session. A file mounted under `/run/secrets/` shows up only as
its path.

1. Write the password to a file in a directory only you can read. The
   file must be readable by the container's `bookclerk` user:

   ```sh
   install -d -m 0700 ~/.config/bookclerk-secrets
   (umask 0022; read -rsp 'Bookclerk auth password: ' pw && printf '%s\n' "$pw" > ~/.config/bookclerk-secrets/auth-password)
   ```

2. Mount it read-only and point `BOOKCLERK_AUTH_PASSWORD_FILE` at it:

   ```sh
   docker run --rm \
     -v bookclerk-config:/config \
     -v bookclerk-data:/data \
     -v ~/.config/bookclerk-secrets/auth-password:/run/secrets/bookclerk-auth-password:ro \
     -e BOOKCLERK_AUTH_PASSWORD_FILE=/run/secrets/bookclerk-auth-password \
     bookclerkd
   ```

A container has no OS keychain, so the key stays in `master.key` on the
`/config` volume, wrapped with this password. Keep the password file off
that volume: a copy of `/config` alone then can't open the key.

> [!WARNING]
> `-e BOOKCLERK_AUTH_PASSWORD` still works, but the value is then part of
> the container's configuration. If you use it, set it in your shell or
> an env file, never on the command line.

`BOOKCLERK_AUTH_PASSWORD_FILE` and `BOOKCLERK_AUTH_PASSWORD` can't both be
set. A named file that is missing, empty, larger than 4 KiB or not UTF-8
stops `bookclerkd` from starting. Surrounding whitespace, such as a
trailing newline, is ignored.

#### Compose, Podman and Kubernetes secrets

Each of these mounts a secret as a file under `/run/secrets/`, which is
what `BOOKCLERK_AUTH_PASSWORD_FILE` reads.

Docker Compose:

```yaml
services:
  bookclerk:
    image: ghcr.io/bookclerk/bookclerk:edge
    volumes:
      - bookclerk-config:/config
      - bookclerk-data:/data
    environment:
      BOOKCLERK_AUTH_PASSWORD_FILE: /run/secrets/bookclerk-auth-password
    secrets:
      - bookclerk-auth-password
secrets:
  bookclerk-auth-password:
    file: ./secrets/auth-password
volumes:
  bookclerk-config:
  bookclerk-data:
```

Podman, from the command line or a Quadlet `.container` unit:

```sh
podman secret create bookclerk-auth-password ~/.config/bookclerk-secrets/auth-password
podman run --rm --secret bookclerk-auth-password \
  -e BOOKCLERK_AUTH_PASSWORD_FILE=/run/secrets/bookclerk-auth-password \
  -v bookclerk-config:/config -v bookclerk-data:/data bookclerkd
```

```ini
[Container]
Secret=bookclerk-auth-password
Environment=BOOKCLERK_AUTH_PASSWORD_FILE=/run/secrets/bookclerk-auth-password
```

Don't use Podman's `type=env` secrets: they put the value back in the
environment.

Kubernetes: mount a `Secret` as a volume (not `env.valueFrom`) and point
the variable at the mounted key:

```yaml
containers:
  - name: bookclerk
    env:
      - name: BOOKCLERK_AUTH_PASSWORD_FILE
        value: /run/secrets/bookclerk/auth-password
    volumeMounts:
      - name: auth-password
        mountPath: /run/secrets/bookclerk
        readOnly: true
volumes:
  - name: auth-password
    secret:
      secretName: bookclerk-auth-password
```

Bookclerk running straight under systemd (not in a container) reads a
`bookclerk-auth-password` credential instead; see
[Keeping the auth password off disk](#keeping-the-auth-password-off-disk).

| Path or variable | Role |
| --- | --- |
| `/config` | `BOOKCLERK_FILES_DIR`: `config.toml`, `library.db` (with `encrypted_secrets`), `master.key`, installed `plugins/` |
| `/data` | The books root (`bookclerk plugins config set local root /data/Audiobooks`) |
| `/opt/bookclerk` | The read-only bundle: hosts, helpers, pinned `workerd`, web app, platform plugins |
| `BOOKCLERK_AUTH_PASSWORD_FILE` | Path of a mounted secret holding the password that wraps `master.key` |
| `BOOKCLERK_DAEMON_LISTEN` | Loopback inside the container by default |

A starting config is in the image at
`/etc/bookclerk/config.example.toml`.

### Publish the web app

Keep operator auth on, and terminate TLS at a proxy:

```sh
docker run -d --name bookclerk \
  -v bookclerk-config:/config \
  -v bookclerk-data:/data \
  -v ~/.config/bookclerk-secrets/auth-password:/run/secrets/bookclerk-auth-password:ro \
  -e BOOKCLERK_AUTH_PASSWORD_FILE=/run/secrets/bookclerk-auth-password \
  -e BOOKCLERK_DAEMON_LISTEN=0.0.0.0:8787 \
  -p 8787:8787 \
  bookclerkd
docker exec bookclerk bookclerk daemon token
```

The second command prints the sealed operator token.
`BOOKCLERK_OPERATOR_TOKEN` (at least 32 characters) overrides it; pass it by name
(`-e BOOKCLERK_OPERATOR_TOKEN`), never with its value on the command line.

### Health check

The image's health check runs `bookclerk daemon health`, which asks the daemon
at its own listen address whether it still answers. It sends no token and opens
no database, so it says that the process serves requests, not that the database
behind it works.

- Docker runs it every 5 seconds while the container starts, for up to three
  minutes, then every 30 seconds. Three failures in a row make the container
  `unhealthy`.
- It follows `BOOKCLERK_DAEMON_LISTEN` and `daemon.listen`, so a changed port
  needs no other setting.
- A failed check is never sent as a [diagnostics report](diagnostics.md).
- Kubernetes ignores it, and so does an image that Podman built in the OCI
  format. See [Health check](install.md#health-check) for a probe to
  configure instead.

### Platform plugins on start

On every start, before it looks for the database plugin, `bookclerkd`
(and the CLI) installs each platform plugin from the `plugins/` folder
beside its executable. It skips a plugin when the files directory already
holds a trusted, byte-identical copy, and records each install in
`install-ledger.json`.

- A fresh `/config` volume boots with a working database, local
  output and cover downloads.
- Upgrading (or rolling back) the image brings the plugins to the build
  that image shipped with.
- A folder of the same name (`sqlite`, `local`, `embedder`,
  `media_download`, `metadata_files`) owned by another install, in
  `/config/plugins` or in a `BOOKCLERK_PLUGIN_DIRS` folder, is left alone,
  with a warning.
- A plugin whose `plugin.toml` this build can't make sense of, such as one that
  only a newer build ships, is left out with a warning. The rest start. A
  `plugin.toml` that can't be read from the disk at all still stops the start.

The same applies to an unpacked platform archive run from its own folder.

### Isolation in Docker

Plugin and media isolation keep their default, `"required"`, in the
image. Both confined tiers work under Docker's default seccomp profile,
which has allowed the `landlock_*` syscalls since Docker 20.10.14. An
older engine refuses those syscalls, and `bookclerkd` says so at startup
instead of quietly running codecs and plugins unconfined.

> [!CAUTION]
> Don't fix that with `--security-opt seccomp=unconfined`: it removes a
> boundary instead of restoring one. Upgrade the engine, or lower
> `isolation` on purpose.

For day-to-day building and testing with a known OpenSSL and Node
toolchain, use the [Dev Container](../contributing/devcontainer.md)
instead.

## Logging

- **`bookclerkd`** writes structured JSON to stderr
  (`daemon.json_logs = true` by default), and to the OS facility:
  journald, macOS `os_log` or the Windows Event Log.
- Lines from plugin jails and media workers are captured and re-emitted
  as tracing events. ANSI codes from piped plugins are stripped, so the
  JSON holds no `\u001b` escapes.
- Spawn-stage text is the same kind of event (`bookclerk::spawn`). It
  goes to raw stderr only when `BOOKCLERK_SPAWN_DIAG` is `1`, `true` or
  `stderr`.
- The **CLI** (`bookclerk`) prints command output only. Tracing is off
  until `-v`, `-vv` or `-vvv` (or `BOOKCLERK_LOG` or `RUST_LOG`).
- The level comes from `BOOKCLERK_LOG`, then `RUST_LOG`, then the daemon
  default `bookclerk=info,warn`. The daemon also always logs the
  [database statement trace](diagnostics.md#database-statement-trace)
  unless the filter names `sql_trace` itself (any level: `sql_trace=off`
  turns it off, `sql_trace=info` hides its DEBUG events too).
- Lines written during a web request or CLI command carry its
  [trace id](diagnostics.md#trace-ids); each daemon response names the
  trace in its `traceparent` header.
- Secrets are redacted, and a diagnostics upload is abandoned if a
  registered secret remains.

Opt-in error reports: [Diagnostics](diagnostics.md). To send logs,
traces and metrics to an observability platform, see
[Observability](observability.md).

## Safe live testing

When testing with real store accounts:

1. Keep `library.auto_acquire = false`.
2. Signing in queues one scan of that account, which downloads nothing.
   After signing in, run `bookclerk library set-scan <account> --scan false`.
3. Acquire **one** title (`--asin`, `--isbn` or a UUID), never the whole
   library.
4. Use the CLI rather than `POST /scan` or `/acquire`, so nothing queues
   in bulk.
5. To sync once without turning scans back on, run
   `bookclerk library scan --account <id>`.

## Next steps

- [Security checklist](security.md): before the server goes public.
- [Configuration](configuration.md): every setting.
- [Backups, updates, import and export](backups.md): recovery points and
  updates.
