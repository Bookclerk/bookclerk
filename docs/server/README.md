# Run a server

This shelf is for whoever runs Bookclerk for a household: the daemon, its
configuration, the plugins it loads and the HTTP API it serves. To try
Bookclerk on your own computer first, see
[Getting started](../guide/getting-started.md).

## Pages on this shelf

- [Install, update and remove](install.md): packages for each system,
  updating, going back and uninstalling.
- [Running Bookclerk](operations.md): the daemon, systemd, Docker and
  logs.
- [Configuration](configuration.md): `config.toml`, environment variables
  and plugin settings.
- [Security checklist](security.md): keys, TLS, sign-in and isolation
  before you expose a server.
- [Database](database.md): SQLite or PostgreSQL, and encrypted
  secrets.
- [Stores reference](stores.md): store plugins, formats and settings.
- [Output and destinations reference](output.md): local and S3
  destinations, naming and packaging.
- [Drop folders](drop-folders.md): a watched folder whose books Bookclerk
  adds to the library.
- [Web app and sign-in reference](sign-in.md): roles, sign-in methods,
  routes and screens.
- [Integrations and sign-in](integrations.md): Audiobookshelf, invites and
  identity providers.
- [Managing plugins](plugins.md): install, approve, configure and place
  plugins; isolation modes.
- [Libraries and branches](branches.md): join a library, branches on
  its database and consent.
- [The library's look](look.md): choose a theme for the web app and
  email.
- [Notifications](notifications.md): channels, routes, patron choices,
  the inbox and the delivery log.
- [Public address](ingress.md): reach the library from the internet
  through an ingress plugin, with no port forwarding.
- [Media worker](media.md): the confined process that handles audio
  files.
- [Uploads](uploads.md): adding books from files, folders and archives,
  limits and review.
- [Playback reference](playback.md): what the daemon stores and serves
  for players.
- [Listening stats](stats.md): how listening is counted, and who sees
  whose.
- [Player apps](player-apps.md): listen in apps made for Audiobookshelf
  servers, through `/player`.
- [Backups, updates, import and export](backups.md): native backups,
  schema backups, updating, Libation and PostgreSQL export.
- [Diagnostics](diagnostics.md): opt-in error reports.
- [Observability](observability.md): send logs, traces and metrics to
  an observability platform through destination plugins.
- [CLI reference](cli-reference.md): every built-in `bookclerk` command
  and option (generated).
- [Web API](api/README.md): every route the daemon serves, with example
  requests and responses (generated).

## Next steps

- [Use Bookclerk](../guide/README.md): the web app from a reader's side.
- [Build plugins](../plugins/README.md): add a store, a destination or
  an integration.
