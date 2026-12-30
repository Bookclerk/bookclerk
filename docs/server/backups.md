# Backups, updates, import and export

This page covers keeping recovery points, updating Bookclerk safely, and
moving a library in or out: to and from Libation, between Bookclerk
installs, and out to Postgres. For a step-by-step move from Libation, see
[Coming from Libation](../guide/from-libation.md).

## Recovery points

A **recovery point** is a backup of the library database's schema and
data, made with `bookclerk db`. Use recovery points before an update and
whenever you want a way back.

| Task | Command |
| --- | --- |
| Show the schema state | `bookclerk db version` |
| Make a recovery point | `bookclerk db backup create --path ./recovery-point.tar.gz` |
| Include plugin databases | `bookclerk db backup create --include-plugin-databases` |
| List recovery points | `bookclerk db backup list` |
| Check one | `bookclerk db backup verify --from <id-or-archive>` |
| Remove old automatic ones | `bookclerk db backup prune` |
| Restore from a file | `bookclerk db restore --from ./recovery-point.tar.gz` |
| Restore by id or time | `bookclerk db restore --from <recovery-point-id-or-timestamp>` |
| Migrate to a schema version | `bookclerk db migrate --to 1` |

Schema backups live only on `bookclerk db`. `export native` makes a files
archive, [Switch backends](database.md#switch-backends) covers offline cutover, and `plugins db`
lists or drops plugin bindings.

### What the schema state means

`bookclerk db version` prints one of:

- `uninitialized`: no schema yet.
- `unreleased@base<n>+<checksum>`: a development schema.
- `frozen@<version>+<checksum>`: a released schema.

`SCHEMA_VERSION = 0` means there are no frozen revisions yet. There is no
released v1 schema yet either.

### What gets kept

- Bookclerk makes a **pre-migrate** recovery point automatically, under
  `$BOOKCLERK_FILES_DIR/backups/`. It keeps the last five, and removes
  ones nothing refers to.
- Recovery points you make yourself (`manual`) are never pruned.

### Restoring

> [!WARNING]
> A restore **replaces** the schema and the data. It does not migrate
> afterwards.

- Bookclerk checks the recovery point's integrity before it changes
  anything.
- The content is in Bookclerk's own format, so it restores onto a
  different database adapter too.
- `migrate --to <older>` can only step down through reversible frozen
  steps, and none exist yet. To go back in time, restore instead.

#### A restore brings back old access

A recovery point holds who could sign in when it was made, and a restore
puts all of it back:

- Sessions, app sign-ins (library cards) and refresh tokens that were
  signed out or revoked since, until they expire.
- Passwords, passkeys and two-step sign-in as they were. A password
  changed because it leaked is the leaked one again.
- People you disabled or removed, and roles and permissions you took away.
- Unused invitations, enrollment links and node credentials you revoked.
- Plugin approvals you withdrew, and the operator token you replaced.

After a restore, before you let others back in:

1. Replace the operator token: `bookclerk daemon token rotate`.
2. In the app, disable each person who shouldn't have access. That signs
   them out too.
3. Set a new password for anyone whose old one may be known. That signs
   them out of Bookclerk and ends their
   [app sign-ins](integrations.md#tokens), such as Audiobookshelf's.
4. Revoke branches with `bookclerk nodes revoke <node_id>`, and unused
   links with `bookclerk nodes invites revoke <link_id>`.
5. Check plugin approvals with `bookclerk plugins list`.

If you restore because of a break-in, do this for everyone, and prefer a
recovery point made before it.

### Plugin databases

`--include-plugin-databases` also saves the databases plugins own (the
`plugin_databases` registry), in Bookclerk's portable format.

- Each database is replaced as a whole on restore. A bundle of several
  databases is not one transaction across them.
- An adapter that can't take part fails closed.
- With SQLite, a restore writes the databases in this library's own files
  directory, also when the recovery point comes from a library in another
  one.
- Plugin schema changes run as host-mediated BookclerkSQL in the
  plugin's own namespace, not through a migration framework of the
  plugin's.

Contributors adding host schema changes: see
[ADR: schema versioning](../adr/schema-versioning.md).

## Updating Bookclerk

Bookclerk has no release yet, so its database layout is a development
layout. There is no upgrade path between two builds whose layouts differ.

A build opens a library whose layout matches it. Otherwise it refuses,
with `unreleased schema checksum … does not match this binary …; recreate
the database (cargo reset --yes)`, rather than reshape the library. See
[ADR: schema versioning](../adr/schema-versioning.md).

### Before you update

1. Make a recovery point with the build you are running now:

   ```sh
   bookclerk db backup create --path ./before-update.tar.gz
   ```

2. Keep a copy of `master.key`, and know your `BOOKCLERK_AUTH_PASSWORD`
   if you set one. If the key is in the OS keychain or sealed with
   `systemd-creds` (`bookclerk config master-key status` says
   `store=keychain` or `store=systemd-creds`), `master.key` only names
   the item: save a recovery copy with
   `bookclerk config master-key export --out <file>` (or from
   Settings → Address and safety in the web app) instead, and restore
   it with `bookclerk config master-key import --from <file>`. Import only
   writes a new `master.key`: if the item was lost but its
   `master.key` pointer is still there, stop every host and move that
   `master.key` aside first.
3. Optionally, save a book list that any build can read:

   ```sh
   bookclerk export libation --path ./LibationFilesOut --force
   ```

> [!CAUTION]
> Without the key (`master.key` or a recovery copy, and its password),
> sealed store sign-ins can't be read back.

### Update

- **An installed package or the Docker image:** follow your system's section of
  [Install, update and remove](install.md).
- **A checkout:** update it with `git pull` and start Bookclerk again with
  `cargo dev --optional`, or rebuild the release binaries and restart the
  service.

### If the new build refuses the library

Pick one:

- **Go back** to the previous build. The library is as it left it, and your
  recovery point still restores there.
- **Start fresh.** Run `cargo reset --yes`, then bring the book list back
  with `bookclerk import libation --from ./LibationFilesOut`. Store
  sign-ins are never exported, so connect the stores again afterwards.

## Copy a whole install

A **native backup** is a `.tar.gz` of the files directory: config,
`library.db`, and any extras you add. Use it to move between Bookclerk
installs. It never holds `master.key`: copy that yourself, or connect the
stores again on the new install.

```sh
bookclerk export native --path ./bookclerk-backup.tar.gz
bookclerk import native --from ./bookclerk-backup.tar.gz --force
```

Optional export flags add more: `--include-plugin-manifests`,
`--include-cache`, `--include-logs` and `--include-plugin-databases`.

### What an export holds

- The library is copied as of one moment, the way a recovery point is, so
  `bookclerkd` may keep running. The copy needs free space for about three
  libraries under `backups/` while it runs.
- Plugin databases are copied as files. Stop `bookclerkd` first: the export
  fails if one changes while it is copied.
- A library in PostgreSQL, or in another folder, is not in the archive. The
  export says so. Use `bookclerk db backup create --path` for it.
- A cache or log file whose name another system couldn't store is left out,
  with a warning.
- `--path /dev/stdout` writes the archive to the command's output, for a pipe
  or a redirect. The summary then goes to stderr. A file it is redirected to
  is made readable by you alone, and the export fails if that can't be done.

> [!WARNING]
> The archive holds `config.toml` with any password in it. Only you can read
> the file, so take care where you copy it.

### What an import accepts

Stop `bookclerkd` before you import. The whole archive is checked before a
file is written, and refused when it holds anything an export doesn't write:

- a name other than `manifest.json`, `config.toml`, `library.db`, a
  `plugin.toml`, or a file under `cache/`, `logs/` or `plugin-databases/`.
  A backup can't replace `master.key`, `node-identity.json` or a plugin's
  program.
- a link or a device, or two names that differ only by case
- more than 200,000 entries or 64 GiB, or a damaged archive

Without `--force`, files you already have stay as they are. `--dry-run`
runs the same checks and changes nothing.

## Import from Libation

Bookclerk imports classic **Libation Files**: settings, accounts and the
SQLite database.

```sh
export BOOKCLERK_FILES_DIR=./BookclerkFiles
bookclerk import libation --from ~/LibationFiles --force
```

`bookclerk migrate import` still works as a hidden alias.

| Flag | Meaning |
| --- | --- |
| `--from` | The Libation Files folder (or `BOOKCLERK_CLASSIC_FILES`) |
| `--force` | Overwrite an existing `config.toml` |
| `--skip-auth` | Does nothing; kept so old scripts still run |
| `--dry-run` | Report what would happen, change nothing |

### What comes across

- **Settings** go to `config.toml`: lossy decrypt, folder and
  file templates, and cover, cue and fix-up flags. The books folder goes to
  the `local` plugin, and the quality, Widevine, xHE-AAC and brand-trim
  choices to the Audible plugin's own settings. The packaging settings
  seed the `core.output` document when the database has none yet. If it
  has one, Bookclerk keeps it and warns.
- **`AccountsSettings.json`** becomes account details in `library.db`,
  without credentials.
- **`LibationContext.db`** becomes Bookclerk's `library.db`. The file is
  only read, and treated as a stranger's: it is refused when it is larger
  than 4 GiB, holds more than 200,000 titles, uses a view or a virtual
  table, or takes longer than two minutes to read.
- **Naming templates and user metadata**, where present.

Example accounts file:
[`examples/AccountsSettings.example.json`](../../examples/AccountsSettings.example.json).

> [!IMPORTANT]
> Store credentials don't come across. IdentityTokens and other
> file-based sign-ins are discarded. After the import, connect Audible
> again from **Accounts**; see [Stores](stores.md).

### After the import

1. Run `bookclerk plugins list` and keep only the stores you use.
   `bookclerk plugins undeploy <id>` retires the rest on this host.
2. Check the accounts with `bookclerk library accounts` and
   `bookclerk library status`.
3. Check the destination with `bookclerk plugins config get local`. The
   import seeds the books folder there.
4. If books are already on disk or in S3, run
   `bookclerk library scan --match-storage`.
5. Keep `library.auto_acquire = false` until a dry run looks right.

How Bookclerk's settings and commands map to Libation's:
[Libation parity](../contributing/research/libation-parity.md).

## Export to Libation

```sh
bookclerk export libation --path ./LibationFilesOut --force
```

This writes `Settings.json`, `AccountsSettings.json` (account details
only) and `LibationContext.db`, for classic tools. Credentials are never
exported; they stay in `encrypted_secrets`.

`LibationContext.db` lists every store account title. Tags, ratings and
finished flags belong to each person, so they are empty unless
`--user <login name or id>` names whose to write.

## Export the library as a spreadsheet

```sh
bookclerk export library --path ./library.csv
bookclerk export library --path ./riley.xlsx --user riley
```

This writes one row per store account title, as CSV, JSON or XLSX (picked
by `--csv`, `--json`, `--xlsx` or the file's extension, CSV otherwise).
`bookclerk library export` is the same command.

- Without `--user` the file lists the whole library, and the `tags` and
  `is_finished` columns are empty (`null` in JSON), because those belong to
  each person.
- With `--user <login name or id>` the file lists the same titles with
  that person's own tags and finished flags.
- `--account` keeps one store account's titles, and ids after the flags
  (ASIN, ISBN, product id or holding id) keep only those titles.

The spreadsheet columns are `asin`, `account_id`, `title`, `authors`,
`narrators`, `series`, `acquire_status`, `pdf_status`, `storage_key`,
`tags` and `is_finished`. JSON has one object per title with the same
fields plus its `holding_id`, `edition_id`, `work_id`, store and listing
details.

## Export to Postgres

```sh
bookclerk export postgres --url-file /run/secrets/export_url
```

The file holds the target's connection URL
(`postgres://user:password@host:5432/dbname`). Without `--url-file` the
command asks for the URL, or reads it from standard input when that isn't
a terminal. It never takes the URL as an argument, because other users of
the machine can read a running command's arguments. The URL must name the
database, because the export empties the tables it writes. As with other
PostgreSQL tools, a user or password the URL leaves out comes from `PGUSER`,
`PGPASSWORD` or your `.pgpass` file, and `PGOPTIONS` applies.

The [TLS rule](database.md#tls) of the library database applies here too:
a target on another machine needs TLS and a certificate that is checked,
unless the URL says `sslmode=require` or `sslmode=disable`.
A relative `sslrootcert` path starts at the current folder.

`bookclerk copydb` is a hidden alias. The default layout matches classic
Libation's EF Postgres schema; `--format flat` picks Bookclerk's flat
layout, one `books` row per account title. Either way the titles come
from the library and leave people's own tags, ratings and finished flags
empty, as `export libation` does without `--user`. See
`bookclerk export postgres --help`.

## Next steps

- [Database](database.md): backends, and moving between them.
- [Security checklist](security.md): what to set up before going public.
- [CLI reference](cli-reference.md): every command and flag.
