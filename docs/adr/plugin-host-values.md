# ADR: Plugins read host values only through consent

- **Status:** Accepted (decisions made with the maintainer on 2026-11-30)
- **Date:** 2026-11-30
- **Updated:** 2026-12-25 (decision 2: two underscores after the id, and an
  approval belongs to one id)
- **Related:** [Plugin capabilities v3](plugin-capabilities-v3.md),
  [Workers RPC and workerd](plugin-workers-rpc-workerd.md),
  [Storage destinations](storage-destinations.md)

## Context

Plugins are moving to workerd so one package runs on every platform. Some
need values that live on the computer rather than in the library
database. The S3 destination is the first: with no keys saved in
Settings, the AWS SDK's default chain reads keys from the environment, a
profile from `~/.aws`, or an instance role from the metadata address.

A jailed guest can reach none of these. Its environment is filtered, its
home folder is its own state folder, and a workerd isolate has no file
system. Two shortcuts were considered and rejected:

- **Host-side special cases** (the host resolves the AWS chain and hands
  the guest short-lived keys) would put one storefront's protocol in the
  host and still leave the next plugin with the same gap.
- **Passing the environment or the home folder through** would hand a
  plugin every secret the host process holds, including its own operator
  token and key password, and would let a plugin ask to write where it
  reads.

Plugin configuration otherwise lives in the database, and Bookclerk reads
only its own `BOOKCLERK_` environment variables.

## Decision

### 1. Two consent tables, read by the host

A manifest may declare `[capabilities.host_env]` (exact variable names)
and `[capabilities.host_files]` (paths), each with a one-line
reason. They mint consent tokens like any other binding
(`host_env:<NAME>`, `host_file:<path>`), and the consent form shows the
names, the variables they come from, the paths and the reasons. The
operator approves or clears each one.

The host reads approved values itself on every `open` and passes them as
two read-only maps, `HOST_ENV` and `HOST_FILES` (`Bindings.hostEnv` and
`Bindings.hostFiles`). The guest never gets an environment variable, a
file handle or a mount. Native and workerd guests receive the same
bindings over the same ABI.

### 2. Variables only under the plugin's own prefix

Name `N` of plugin `id` is read only from
`BOOKCLERK_PLUGIN_<ID>__N`, never from `N`. The operator sets each value
explicitly for that plugin, nothing outside the prefix can reach a
plugin, and names starting with `BOOKCLERK_` are refused so a plugin
can't name the host's own settings.

Two underscores separate the id from the name. An id can't contain two in
a row, so no two plugins share a variable. With one underscore, `s3_aws`
asking for `SECRET_ACCESS_KEY` would have read the variable set for the
`s3` plugin's `AWS_SECRET_ACCESS_KEY`.

The id is part of the approval. A package can't change its `id` in a
later version, and a grant given under one id doesn't cover another.

### 3. Read-only, with no way to ask for more

There is no write form of either table. The host never writes a granted
path. A folder grants the regular UTF-8 files directly inside it, not its
subfolders. Sizes are capped (8 KiB per value, 16 KiB per file, 32 KiB
and 64 entries in all) so the values fit beside the other bindings on
every invocation.

### 4. Paths beyond the home folder, protected folders never

A path may start at `~`, at a named per-user folder (`xdg-config`,
`xdg-data`, `xdg-cache`, `xdg-documents`, `xdg-download`, `xdg-music`,
borrowed from Flatpak's filesystem permissions and resolved to each
operating system's own folder), or be absolute (`/<path>`, `C:/<path>`),
so a key on a mounted drive is reachable. A manifest names the same path
on every host; a path for another operating system is not read.

One protected list applies on every operating system and can't be
approved past: Flatpak's reserved system folders extended to macOS and
Windows (with the `/run/media` and `/var/home`-style holes removable
media and immutable distributions need), other programs' keys, sign-ins
and browser profiles in the home folder, and Bookclerk's own
files-directory state. Manifests naming
one are refused, and the host checks the resolved path again with every
symlink followed on each read, so neither the path nor a link inside an
approved folder can reach one. Path settings the host hands a plugin,
such as the local destination's output root, go through the same check
and may also not hold a protected folder. One may be inside the files
directory wherever that is, since a server keeps it under `/var/lib`.

An operator who wants a requested path read from somewhere else points
it there on the consent form, typing an absolute path or, in the desktop
window, choosing one with the system's own file or folder picker. The
target is part of the grant, so changing it changes the grant's revision.
The plugin still sees the value under the path its manifest wrote and
never learns the target. The target is checked against the protected
folders when it is approved and again on every read, the same as any
path. The host checks the path with every link followed, then opens
exactly that path and refuses a link anywhere in it, so a path swapped in
between is not read, and a file in a
plugin's own scratch folders is never read as a host value. A library's owner grants its joined branches no targets; each
install points its own.

### 5. Fresh on every open, redacted in logs

Values are read again on each `open`. A changed value reopens the guest
with it, which is how rotated keys arrive, and a revoked grant removes
the value on the next open. Every `HOST_ENV` value is registered for log
redaction before it leaves the host, and so is everything in a granted
file that may be a secret, whatever its format: the whole file, each
`key = value` value, each other line that is not a section or a comment,
and each JSON string, when it is 16 characters or more. Files are kept
within the size limits while they are read, so a large folder costs no
more than the limits.

## Consequences

- The S3 destination can move to workerd and run the AWS credential
  chain itself: keys from `HOST_ENV`, profiles from `HOST_FILES`, and
  instance or container roles through an ordinary network grant to the
  metadata address. The host stays free of AWS code.
- Plain `AWS_*` variables a platform sets are not picked up. The
  operator re-exports the ones a plugin should see under its prefix.
- Flows that write their own cache, such as AWS IAM Identity Center
  token refresh, are not supported.
- Values are per node: a plugin deployed on several nodes reads each
  node's own variables and files.
- A value a plugin derives from a file (a decoded or re-encoded secret)
  is not known to the redactor. A plugin that logs what it parsed is
  responsible for not doing so.
