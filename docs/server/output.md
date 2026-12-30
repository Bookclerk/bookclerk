# Output and destinations reference

This page sets up where Bookclerk writes finished books: a folder, an S3
bucket, or both. It also covers file naming and formats. For a
plain-language overview, see [Where your books go](../guide/where-books-go.md).

When an acquire job names a single title, Bookclerk resolves its holdings
and checks each destination’s recorded copy and planned output keys. It
can reuse an adopted file under its original name or a surviving copy on
a secondary destination. Destination change tracking keeps known copies
current. To discover files elsewhere in the bucket or repair their
layout, run storage matching across the library.

## How destinations work

A **destination** is a plugin that stores finished audio and its sidecar
files.

- Each destination is a plugin instance, deployed per host.
- Several can be on at once. An acquire writes to every destination
  deployed on the host that runs it whose filter takes the book (see
  [Choosing which books a destination takes](#choosing-which-books-a-destination-takes)).
- A destination's settings are its plugin settings. Change them with
  `bookclerk plugins config …` or in **Settings → Plugins**; see
  [Managing plugins](plugins.md#enabling-and-settings-database).

A library with no destination at all still lists books, looks after the
wishlist and suggests new ones. Its web app shows no **Acquire** and no
**Play**, and **Activity** says that the library has no storage.

| Destination | Package | Credentials | On by default |
| --- | --- | --- | --- |
| Local filesystem | `local` (platform) | none | Yes, on every host at enrollment |
| S3 / MinIO | `s3` (optional) | Sealed keys, or AWS credentials the host shares | No, until `bookclerk plugins deploy s3` |
| Cloudflare R2 | `r2` (optional) | Sealed R2 keys | No, until `bookclerk plugins deploy r2` |
| Backblaze B2 | `b2` (optional) | A sealed B2 application key | No, until `bookclerk plugins deploy b2` |

Any other plugin with a `storage` entrypoint is a destination too, and an
acquire writes to it like the built-in ones. The exception is a storage
instance made a [drop folder](drop-folders.md): Bookclerk reads books from
it and never writes acquired books into it.

- Each deployed plugin instance is its own destination, named by its
  plugin instance id. That id is what upload records and `edition_files`
  keep, so two instances of one plugin (two buckets, say) are two
  destinations, and an acquire writes to both. Add one with
  `bookclerk plugins instances create s3 --name "Backup bucket"`, then
  deploy it ([plugin instances](plugins.md#instances)).
- Destinations are ordered by instance id. The first one is the primary
  destination: the library records its key as the title's storage key.
- Every destination receives the same name, and stores it under the key
  it can hold (see [Keys each destination stores](#keys-each-destination-stores)).

### Keys each destination stores

The naming templates render one **host key** for a file: folder names
joined by `/`, each one non-empty, never `.` or `..`, with no `\` or
control characters, at most 1024 bytes in all. The host key doesn't change
between destinations. Each destination's plugin then turns it into the key
it actually stores, and that key is what Bookclerk writes, checks for and
records for that destination:

- `local` stores a path that the host's file system accepts. On Windows it
  replaces `< > : " | ? *`, trims trailing dots and spaces, and prefixes
  reserved device names such as `CON` with `_`. Every platform keeps each
  folder or file name within 255 bytes (255 UTF-16 units on Windows),
  shortening the name before its extension.
- `s3` stores an object key without the characters S3 advises against,
  such as `\`, `{`, `}`, `^`, `%` and `|`, and fits the whole key, its prefix
  included, into 1024 bytes. It shortens the file name before its
  extension first, then the longest folder names.
- `r2` and `b2` follow the same object-key rules as `s3`.
- A third-party destination translates keys when it declares
  `storage.translateKeys` ([plugin ABI](../plugins/abi.md#translating-keys)).
  One that doesn't stores the host key as written.

So the same book can sit at `Ann Author/Dune: Messiah.m4b` in a bucket and
at `Ann Author/Dune_ Messiah.m4b` on a Windows disk.

## Local filesystem

The `local` plugin writes to a folder. It may write only to its `root`,
plus its own `plugin-state/<plugin-key-fs-id>/data` and `tmp` folders.

The `root` itself may be a symlink. Below it, Bookclerk follows none: a
symlink or a Windows junction inside the folder is left out of listings,
and reading, writing or deleting a file through one is refused, wherever it
points. On Linux and macOS, mount a disk inside the folder instead of
linking to it. Windows treats a disk mounted at a folder as a junction, so
give that disk a storage destination of its own there.

| Setting | Default | Notes |
| --- | --- | --- |
| `root` | `Audiobooks` | A relative path resolves under `BOOKCLERK_FILES_DIR` |
| `prefix` | `""` | Key prefix inside the root |
| `watch` | `false` | Notice files added, changed or removed outside Bookclerk right away (see [Watching the folder](#watching-the-folder)) |
| `naming_profile`, `folder_template`, `file_template`, `chapter_file_template` | from `core.output` | Naming for this destination only |

To move the library folder:

```sh
bookclerk plugins config set local root /data/Audiobooks
bookclerk plugins config get local
```

Bookclerk moves, renames and checks files in this folder directly. How it
does so depends on the file system each file is on, since a folder inside
the library can be another mount.

On a local disk:

- A move is a rename, so a reader never sees a half-moved file. The
  `.bookclerk-meta.json` sidecar moves with its file.
- A move that must not replace a file links it to the new name first,
  which fails if a file is already there. On a file system without hard
  links (FAT or exFAT, for example) it checks for the file just before the
  rename instead.
- A write that must not replace a file uses the same link step. A write
  that must replace only the file Bookclerk last read checks it just before
  the rename. Bookclerk's own writes cannot slip into that moment, but a
  program outside Bookclerk writing the same file at that instant can.

On a network share (NFS, SMB, AFP, WebDAV, a Windows network drive) or a
FUSE mount (sshfs, rclone, mergerfs and the like):

- Bookclerk never uses hard links. A retried NFS request can report that a
  link failed after it succeeded, and many of these file systems fake hard
  links or have none. Writes and moves that must not replace a file check
  just before the rename instead, and report that they were not atomic.
- A file's change signature is its size and modification time only.
  Inode numbers and change times can shift after a remount without the file
  changing.

Between two file systems (a move into a folder that is another mount),
Bookclerk copies the file, syncs it to disk, checks its size, and only then
deletes the original.

### Watching the folder

With `watch` on, the plugin asks the operating system to tell it whenever a
file in the folder is added, changed, renamed or removed, and keeps a list
of those changes. Bookclerk reads the list instead of walking the whole
folder, so changes made by other programs show up within minutes (see
[Noticing changes made outside Bookclerk](#noticing-changes-made-outside-bookclerk)).

```sh
bookclerk plugins config set local watch true
```

Things to know:

- **It keeps the plugin running.** Plugins normally stop after a few idle
  minutes. A watching plugin stays up while its watch works, because the
  list lives in its memory. That costs a few megabytes (see
  [the record](../adr/event-delivery-model.md#decision)).
- **Local disks only.** On a network share or a FUSE mount the operating
  system is not told about changes made by other machines, so the plugin
  does not watch there, and Bookclerk keeps finding changes by listing.
- **Listing stays the backstop.** When the watch cannot vouch for what it
  saw (the plugin restarted, the operating system dropped events, more than
  16,384 changes piled up unread, or a whole folder was moved), Bookclerk
  lists the folder once and carries on from there.
- On Linux each watched folder uses one inotify watch. A library with more
  folders than `fs.inotify.max_user_watches` allows stops the watch, and
  Bookclerk falls back to listing.

Change signatures need a modification time that moves with every write.
FAT keeps it to 2 seconds and exFAT to 10 milliseconds, so two writes of
the same size within that window can look alike.

## S3 and MinIO

The `s3` plugin writes to an S3 bucket or any S3-compatible service. It
runs in a workerd isolate, like `r2` and `b2`, and talks to the bucket over
the S3 API itself.

| Setting | Default | Notes |
| --- | --- | --- |
| `bucket` | none | Required |
| `region` | `us-east-1` | |
| `endpoint` | none | MinIO or another S3-compatible host; a bare hostname gets `https://`. You approve the host on the consent form |
| `force_path_style` | `false` | Amazon S3 only; a custom `endpoint` is always addressed path style |
| `prefix` | `library/` | |
| `notification_queue_url` | none | Amazon SQS queue that receives the bucket's object events (see [Following changes in the bucket](#following-changes-in-the-bucket)) |
| `naming_profile`, `folder_template`, `file_template`, `chapter_file_template` | from `core.output` | Naming for this destination only |
| `access_key_id`, `secret_access_key`, `session_token` | none | Secrets, sealed in the database |

### Set up a bucket

1. Name the bucket:

   ```sh
   bookclerk plugins config set s3 bucket my-audiobooks
   ```

2. For MinIO or another S3-compatible service, set its address:

   ```sh
   bookclerk plugins config set s3 endpoint http://minio:9000
   ```

   The plugin reaches exactly that host and port, once you approve it on
   the plugin's consent form. A host on your own network, or on this
   machine, also needs its address range approved there. Requests to a
   custom endpoint always use path-style addresses
   (`http://minio:9000/<bucket>/<key>`), because `<bucket>.minio` is not
   the host you approved.

3. Enter the keys. Each command reads the value from stdin:

   ```sh
   bookclerk plugins config set s3 access_key_id --secret
   bookclerk plugins config set s3 secret_access_key --secret
   ```

4. Deploy the plugin:

   ```sh
   bookclerk plugins deploy s3
   ```

### Credentials

The plugin looks for keys in this order and uses the first it finds:

1. The `access_key_id` and `secret_access_key` secrets (with
   `session_token` for temporary keys), sealed in the database.
2. Variables you set for the plugin in the host's environment, named
   with the plugin's prefix (note the two underscores): `BOOKCLERK_PLUGIN_S3__AWS_ACCESS_KEY_ID`,
   `BOOKCLERK_PLUGIN_S3__AWS_SECRET_ACCESS_KEY` and
   `BOOKCLERK_PLUGIN_S3__AWS_SESSION_TOKEN`. Bookclerk never reads the bare
   `AWS_*` names.
3. A profile in `~/.aws/credentials` and `~/.aws/config`: the one
   `BOOKCLERK_PLUGIN_S3__AWS_PROFILE` names, or `default`. The host reads
   the files and hands the plugin their contents; the plugin cannot write
   to them.
4. ECS task credentials, when `BOOKCLERK_PLUGIN_S3__AWS_CONTAINER_CREDENTIALS_RELATIVE_URI`
   or `…_FULL_URI` is set (with `…_AWS_CONTAINER_AUTHORIZATION_TOKEN` when
   the endpoint needs one). The full URI must be on `169.254.170.2`.
5. The EC2 instance role, read over IMDSv2, unless
   `BOOKCLERK_PLUGIN_S3__AWS_EC2_METADATA_DISABLED` is `true`.

Steps 2 to 4 use [values from the host](../plugins/capabilities.md#values-from-the-host): the plugin's
consent form lists every variable and file it asks for, and it gets only
the ones you approve. Temporary keys from steps 4 and 5 are fetched again
five minutes before they expire.

> [!NOTE]
> ECS sets `AWS_CONTAINER_CREDENTIALS_RELATIVE_URI` in the task's
> environment, not the prefixed name. Copy it in the task definition or the
> container's entrypoint, for example
> `BOOKCLERK_PLUGIN_S3__AWS_CONTAINER_CREDENTIALS_RELATIVE_URI=$AWS_CONTAINER_CREDENTIALS_RELATIVE_URI`.

A profile that assumes a role (`role_arn`), uses IAM Identity Center
(SSO), runs a `credential_process` or reads a web identity token is
refused with a message naming it, even when the same profile also holds
static keys (the AWS SDKs would use the role, not those keys). Give the
plugin static or temporary keys for those setups instead. A `default` profile that only sets a region (no
keys and none of those) is passed over, so the container or instance role
still answers; a profile named in `AWS_PROFILE` that has no credentials is
refused.

### Moves and conditional writes

S3 has no rename, so a move copies the object inside the bucket and then
deletes the original. The copy names the original's ETag, so if something
rewrites the original during the copy, the copy fails and the move reports
a conflict instead of mixing two versions.

A write that must not replace an object, or must replace only the object
Bookclerk last read, sends `If-None-Match` or `If-Match` with the upload,
and the service refuses it if another writer got there first. Amazon S3
enforces both headers. Some S3-compatible services accept them but ignore
them, so on a custom `endpoint` the plugin checks the bucket once, the
first time it needs them: with a scratch object under `.bookclerk-probe/`,
it tries a plain upload and the completion of an upload in parts with each
header, all of which should be refused, and then removes the scratch
object. When the bucket does not refuse all four, Bookclerk checks each
condition just before the write instead, and a writer outside Bookclerk
can slip into that moment.

A [drop folder](drop-folders.md) removes a file only while it is still the
version Bookclerk listed, by sending `If-Match` with the delete. Amazon S3
enforces that; it needs `s3:GetObject` besides `s3:DeleteObject`. Many
S3-compatible services ignore the header and delete anyway, even some that
enforce it on uploads, so on a custom `endpoint` the plugin tries it on a
scratch object of its own first. Where the service fails that test, the
plugin refuses such deletes and the drop folder keeps its files.

Large files go up in parts. A failed upload is cancelled, but one the
plugin was stopped in the middle of stays in the bucket until a lifecycle
rule removes it, so give the bucket a rule that aborts incomplete
multipart uploads after a few days.

Listings carry each object's ETag and modification time, so Bookclerk can
tell which objects changed without reading them.

### Following changes in the bucket

Bookclerk finds files that other programs add, change or remove by listing
the bucket on a schedule. On Amazon S3 it can also follow the bucket's
event notifications, so it only reads what changed.

1. Create an Amazon SQS standard queue for this bucket, and let the bucket
   send to it (the queue's access policy allows `s3.amazonaws.com` to call
   `sqs:SendMessage` for the bucket).
2. Send the bucket's `s3:ObjectCreated:*` and `s3:ObjectRemoved:*` events
   to the queue in one of these ways:
   - An event notification on the bucket that targets the queue.
   - An event notification that targets an SNS topic the queue subscribes
     to. The topic's access policy allows `s3.amazonaws.com` to call
     `sns:Publish`, and the queue's policy allows `sns.amazonaws.com` to
     call `sqs:SendMessage` for the topic.
   - EventBridge: turn on **Send notifications to Amazon EventBridge** in
     the bucket's event notification settings, then add a rule for the
     bucket's `Object Created` and `Object Deleted` events that targets the
     queue. The queue's policy allows `events.amazonaws.com` to call
     `sqs:SendMessage` for the rule.
3. Let the plugin's credentials call `sqs:ReceiveMessage`,
   `sqs:DeleteMessage` and `sqs:ChangeMessageVisibility` on the queue.
4. Give the plugin the queue's URL:

   ```sh
   bookclerk plugins config set s3 notification_queue_url \
     https://sqs.us-east-1.amazonaws.com/123456789012/my-audiobooks-events
   ```

Things to know:

- **One reader per queue.** Each message goes to whoever receives it, so
  nothing else may read the queue, and only one destination on one node
  should name it. A queue can carry events for several buckets; the plugin
  skips other buckets and keys outside its `prefix`. Its receipts are kept
  per queue, bucket and prefix, so changing either setting starts over
  with one listing.
- **Messages wait for Bookclerk.** The plugin deletes a message only after
  Bookclerk has taken the changes in it. Until then the message stays
  hidden for 12 hours, after which the queue offers it again. It keeps the
  receipts it needs to delete messages under its `HOME`, so they survive
  the plugin sleeping between checks.
- **Listing stays the backstop.** After the queue is first set, after the
  plugin loses its receipts, when a message cannot be read, or when the
  plugin could not hand a message back to the queue (or stopped in the
  middle of receiving), Bookclerk
  lists the bucket once and carries on from there. Messages that the queue
  drops (its retention ran out, or a dead-letter queue took them) are found
  by the next scheduled listing.
- Only Amazon SQS queues are read for now. MinIO and other S3-compatible
  services deliver their events elsewhere, so Bookclerk lists those buckets.

### Matching existing files

Object user metadata, and the local `.bookclerk-meta.json` files, let
`--match-storage` match books without downloading them. S3 timestamps
follow `output.creation_time` and `output.last_write_time`.

A match leaves files where they are. To move matched audio and its
sidecars onto your naming layout instead, set
`library.fix_storage_layout = true`.

Matching works per edition. When two accounts own the same book, its file
is matched once and both accounts see it as acquired. When the file is
gone, the account whose acquire recorded it marks the book not acquired.
`bookclerk library convert` also adds a copy to each edition once, through
that account.

## Cloudflare R2

The `r2` plugin writes to a Cloudflare R2 bucket through R2's S3 API. R2
enforces the `If-None-Match` and `If-Match` headers, so a write that must
not replace an object, or must replace only the object Bookclerk last
read, sends the condition with the upload and R2 refuses it if another
writer got there first; unlike the `s3` plugin, it needs no probe. R2 does
not document a condition on deletes, so a drop folder on R2 keeps its files
after ingest unless R2 passes the same delete test as an S3-compatible
service (see [Moves and conditional writes](#moves-and-conditional-writes)).
A move
copies the object and then deletes the original, as for `s3`. The plugin
follows the bucket's changes through a Cloudflare Queue instead of Amazon
SQS.

Large files go up in parts. R2's default lifecycle rule removes parts of
an upload that never finished after seven days, so keep that rule on the
bucket.

| Setting | Default | Notes |
| --- | --- | --- |
| `account_id` | none | Required. The Cloudflare account that owns the bucket (32 hex digits) |
| `jurisdiction` | `default` | `default`, `eu` or `fedramp`: where the bucket was created, which picks its endpoint |
| `bucket` | none | Required |
| `prefix` | `library/` | |
| `notification_queue_id` | none | Id of the Cloudflare Queue that receives the bucket's events (see [Following changes in an R2 bucket](#following-changes-in-an-r2-bucket)) |
| `naming_profile`, `folder_template`, `file_template`, `chapter_file_template` | from `core.output` | Naming for this destination only |
| `access_key_id`, `secret_access_key` | none | Required secrets: an R2 API token's S3 keys |
| `queue_api_token` | none | Secret: a Cloudflare API token, needed only with a queue |

### Set up an R2 bucket with the guided setup

The guided setup creates the bucket (or uses yours, if you already own
one of that name) and an API token that can read and write that one
bucket's files and nothing else. It fills in the account, bucket and keys.

1. In the Cloudflare dashboard, create an account API token with
   **Workers R2 Storage: Edit** and **Account API Tokens: Edit**. The
   setup uses it once and does not store it; you can delete it afterwards.
2. In **Settings → Plugins**, open the R2 instance, then **Create what it
   needs** under **Set it up for me**. Choose a bucket name (and a
   jurisdiction, if you need one), paste the token and select **Set it
   up**. Leave the account ID empty when the token can see only one
   account.
3. Approve the plugin's network access and deploy it, as in steps 4 and 5
   below.

Running the setup again creates a fresh bucket token and deletes the old
one. Before you delete the instance, **Remove what this created** deletes
the bucket token; it needs a token like the one in step 1. It never deletes
the bucket or your books.

> [!NOTE]
> The guided setup runs under the plugin's normal network grant: it calls
> `api.cloudflare.com`, which the plugin already lists for the queue.

### Set up an R2 bucket by hand

1. In the Cloudflare dashboard, create an R2 API token with **Object Read
   & Write** on the bucket, and note its access key ID and secret access
   key.
2. Set the account and bucket:

   ```sh
   bookclerk plugins config set r2 account_id 3f4b7e3dcab231cbfdaa90a6a28bd548
   bookclerk plugins config set r2 bucket my-audiobooks
   ```

   For a bucket created in a jurisdiction, also set
   `bookclerk plugins config set r2 jurisdiction eu`.

3. Enter the keys. Each command reads the value from stdin:

   ```sh
   bookclerk plugins config set r2 access_key_id --secret
   bookclerk plugins config set r2 secret_access_key --secret
   ```

4. Approve the plugin's network access when you enable it. It reaches
   `*.r2.cloudflarestorage.com` for the bucket and `api.cloudflare.com` for
   the queue, both on port 443.
5. Deploy the plugin:

   ```sh
   bookclerk plugins deploy r2
   ```

### Following changes in an R2 bucket

Without a queue, Bookclerk lists the bucket on a schedule to find files
that other programs add, change or remove. With one, it reads only what
changed.

1. Create a Cloudflare Queue, and turn on **HTTP pull** as its consumer.
2. Add an event notification rule to the bucket that sends object-create
   and object-delete events to the queue. A rule can be limited to the
   destination's `prefix`.
3. Create a Cloudflare API token with **Queues Read** and **Queues Write**
   on the account, and enter it:

   ```sh
   bookclerk plugins config set r2 queue_api_token --secret
   ```

4. Give the plugin the queue's id (the 32-hex-digit id on the queue's
   page, not its name):

   ```sh
   bookclerk plugins config set r2 notification_queue_id 0123456789abcdef0123456789abcdef
   ```

The queue works like an SQS queue for the `s3` plugin (see
[Following changes in the bucket](#following-changes-in-the-bucket)):

- **One queue per destination.** Nothing else may consume it, and only
  one destination on one node should name it. Events for other accounts,
  buckets, or keys outside the `prefix` are skipped and acknowledged, so
  they are gone for any other reader. Limit the bucket's rule to the
  destination's `prefix` rather than sharing a queue.
- **Messages wait for Bookclerk.** The plugin acknowledges a message only
  after Bookclerk has taken the changes in it. Until then it stays leased
  for 12 hours, after which the queue offers it again. The plugin keeps
  its lease ids under its `HOME`.
- **Listing stays the backstop.** After the queue is first set, after the
  plugin loses its lease ids, or when a message cannot be read, Bookclerk
  lists the bucket once and carries on from there. Messages the queue
  drops when its retention runs out are found by the next scheduled
  listing.

A replayed staged commit checks the published object's token, size and
available digest. When a prior publication succeeded but stage cleanup
failed, S3, R2 and B2 retry cleanup without creating another version.
If S3 or R2 published a multipart object but its checksum sidecar write
failed, a retry streams the published bytes and compares their SHA-256
with the staged digest. It restores the sidecar for that ETag before
removing the stage. A changed object or mismatched checksum keeps the
stage available for investigation.

## Backblaze B2

The `b2` plugin writes to a Backblaze B2 bucket through B2's native API.
It runs as a workerd isolate (TypeScript), like the metadata plugins.

| Setting | Default | Notes |
| --- | --- | --- |
| `bucket` | none | Required. The bucket's name |
| `prefix` | `library/` | |
| `naming_profile`, `folder_template`, `file_template`, `chapter_file_template` | from `core.output` | Naming for this destination only |
| `application_key_id`, `application_key` | none | Required secrets: a B2 application key |
| `webhook_signing_secret` | none | Secret: turns on the change feed (see [Following changes in a B2 bucket](#following-changes-in-a-b2-bucket)) |

It works like the other object stores, with these differences:

- **Large files.** A file over 8 MiB goes up in parts, with at most two
  parts' worth of memory held by the plugin (it reads two ahead, and a
  retry resends the part it holds). One plugin call may make at most
  1,000 requests, so the parts of one file share an upload URL, and a
  write whose length is known picks parts large enough to stay within
  900 of them (20 MiB parts for an 18 GB file). A write of unknown length
  uses 8 MiB parts, which caps it near 7 GB. An upload that fails part
  way is cancelled. If the cancel fails too, the unfinished file stays in
  the bucket (and is billed) until a later delete of that name or a
  lifecycle rule removes it.
- **Deleting versions.** B2 keeps old versions of a file. Drop folder
  cleanup removes only the listed file version. If an older upload, copy,
  or unfinished large file could surface, cleanup keeps the listed file
  and its history. An ordinary destination
  delete removes all of the file's versions, oldest
  first, so none stay billed behind a hide marker and a delete that stops
  part way never brings back an older version. A name with more than
  10,000 versions is refused instead of half deleted.
- **Metadata.** Each file stores its SHA-256 and, for a staged write,
  its commit token as B2 file info. A copy reads the source version's
  complete file info by ID to preserve metadata such as content encoding.
  Whole-file writes and copies carry a request identifier when it fits
  within the metadata entry and encoded byte limits. If a
  reply is lost, Bookclerk searches the exact name for the recorded version
  before sending another request. Without room for an identifier, a lost
  reply stops the operation for verification.
- **Checked writes.** B2 cannot write a file only if it is new or
  unchanged. For such a write the plugin writes first, then reads the
  name's versions, and withdraws its own version when another program's
  write got in first; the write then fails as a conflict. Of two writers
  racing, the one B2 lists first stands. A reader can see the withdrawn
  version for that moment, so Bookclerk treats these writes as not
  atomic. Moves are a copy and then a delete.

### Set up a B2 bucket

1. In the Backblaze web app, create an application key with **Read and
   Write** access to the bucket. Note its keyID and its application key,
   which is shown only once. A key limited to a file-name prefix works
   when the destination's `prefix` is inside it.
2. Set the bucket:

   ```sh
   bookclerk plugins config set b2 bucket my-audiobooks
   ```

3. Enter the key. Each command reads the value from stdin:

   ```sh
   bookclerk plugins config set b2 application_key_id --secret
   bookclerk plugins config set b2 application_key --secret
   ```

4. Approve the plugin's network access when you enable it. It fetches
   from `*.backblazeb2.com` for the API and downloads and `*.backblaze.com`
   for uploads. It also keeps its change feed's state in the library
   database (`[[kv_namespaces]]`).

   > [!NOTE]
   > Version 0.2.0 moved the plugin from a native guest to a workerd
   > isolate. Its grant changed from TCP ports to fetch domains plus a KV
   > namespace, so an upgraded install asks you to approve it again.
5. Deploy the plugin:

   ```sh
   bookclerk plugins deploy b2
   ```

The plugin signs in to B2 on its first call, not when it starts. A wrong
key or bucket shows up as an error on the first write or listing.

### Following changes in a B2 bucket

Without a change feed, Bookclerk lists the bucket on a schedule to find
files that other programs add, change or remove. With one, B2 tells
Bookclerk what changed through
[event notifications](https://www.backblaze.com/docs/cloud-storage-event-notifications)
posted to the library's webhook.

The feed needs:

- A library that outside services can reach: `integrations.public_origin`
  set to an `https` address on the Internet, and `plugins.webhooks` left
  at `auto` (see [Inbound webhooks](../plugins/abi.md#inbound-webhooks-webhooks)).
  The node that origin reaches must run the destination.
- An application key that may also manage the bucket's notifications
  (`readBucketNotifications` and `writeBucketNotifications`). Event
  notifications may need turning on for the account by Backblaze first.

To turn it on, pick 32 random letters and digits as the signing secret,
and enter them. The command reads the value from stdin:

```sh
bookclerk plugins config set b2 webhook_signing_secret --secret
```

On its next check the plugin adds three event notification rules to the
bucket, named `bookclerk-<16 hex digits>-created`, `-deleted` and
`-hidden`, for the destination's `prefix`. They send every object event
to the webhook URL, signed with the secret, and Bookclerk refuses any
request whose signature does not match. The bucket's other rules are
kept as they are.

- **Rules follow the settings.** The plugin checks the rules every hour
  and rewrites them when they are missing, suspended by B2, or point at
  an old URL or secret. A bucket holds at most 25 rules, and B2 refuses
  two rules for the same kind of event whose prefixes overlap (such as
  `library/` and `library/new/`, or any prefix and an empty one). When the
  three don't fit, or B2 refuses them, Bookclerk keeps listing.
- **Turning it off removes them.** Unset the secret, or let the library
  lose its public address, and the plugin removes the rules it added on
  its next check.
- **Listing stays the backstop.** After the rules are first added or
  rewritten, or when the host dropped requests it could not keep,
  Bookclerk lists the bucket once and carries on from there. B2 sends
  each event at least once but gives up on a request after a few
  seconds, so an event lost while the library was unreachable is found
  by the next scheduled listing.
- **Test events fail.** The **Test rule** button in the Backblaze web app
  may sign its event with another key, so Bookclerk refuses it with 401.

## Choosing which books a destination takes

Every destination takes every book until you give it a filter. A filter
is a list of rules, each a field, one value and include or exclude:

| Field | Value |
| --- | --- |
| `patron` | A user id: books held by a store account linked to that user |
| `storefront` | A storefront plugin's alias, such as `audible` or `libro` (case does not matter) |
| `account` | A store account's id at its store |
| `media_kind` | `book` or `podcast` (a podcast episode is a podcast) |
| `format` | A copy's format: `m4b`, `mp3`, `mp3_chapters` or `original` (see [Keeping several copies](#keeping-several-copies); case does not matter) |
| `quality` | A copy's quality, such as `original`, `64k-mono` or `v2` (case does not matter) |

With no include rule, the destination takes every book the exclude rules
allow. With any include rule, it takes only books that match at least one.
An exclude rule always wins.

`format` and `quality` rules choose copies, not books. The other rules
decide whether a destination takes a book; then the `format` and
`quality` rules decide which of the library's copies of it the
destination receives, by the same include and exclude logic among
themselves. A destination with no `format` or `quality` rule receives
every copy.

1. Find the destination's instance id with
   `bookclerk plugins instances list`.
2. Set its filter, for example to keep podcasts out of a bucket:

   ```sh
   bookclerk plugins instances filter set <instance> --exclude media_kind=podcast
   ```

3. Check it with `bookclerk plugins instances filter get <instance>`, or
   remove it with `bookclerk plugins instances filter clear <instance>`.

The web API reads and writes the same filter at
`/api/config/plugin-instances/{id}/filter`.

Before an acquire of a book starts, Bookclerk works out which destinations
take it. The book is written to those destinations only. When none takes
it, the acquire of that book fails at once with "no destination accepts
this book", before anything is downloaded.

> [!NOTE]
> A changed filter applies to acquires that start afterwards. Files that
> are already stored stay where they are. A destination whose filter now
> takes an edition it has no copy of gets one from the next acquire run
> (see [Several destinations](#several-destinations)).

The same holds when a branch acquires a book for the library: the
library works out the destinations that take each book and the branch
uploads it to those only.

## Keeping several copies

A library can keep more than one copy of every book: the main output
(`output.format`), plus up to eight more in other formats or at other
qualities. A small MP3 for an old player beside the M4B is the usual
case. List the extra copies in `output.copies`, each written
`format:quality`:

```sh
bookclerk config set output.copies "mp3:64k-mono,mp3_chapters:v4"
```

| Format | Output | Qualities |
| --- | --- | --- |
| `m4b` | One M4B with tags and chapters (`enriched_m4b`) | `original` |
| `mp3` | One MP3 (`single_mp3`) | A bitrate or a VBR level |
| `mp3_chapters` | One MP3 per chapter (`split_mp3_by_chapter`) | A bitrate or a VBR level |
| `opus` | One Ogg Opus file with tags and chapters (`opus`) | An Opus bitrate |
| `original` | The store's files as delivered (`none`) | `original` |

A quality is `original` (the store's audio, repackaged without
re-encoding), a constant bitrate the MP3 encoder writes (`64k`, `96k`,
`128k`, `160k`, `192k`, `256k` or `320k`), or a LAME VBR level from `v0`
(best) to `v9`. An Opus copy takes an Opus bitrate instead: `16k`,
`24k`, `32k`, `48k`, `64k`, `96k` or `128k`, which the encoder targets
in variable bitrate. A bitrate or VBR level may end in `-mono` to mix the
copy down to one channel; without it, a copy keeps the source's channels,
up to stereo. Opus is an advanced format: fewer players open it than M4B
and MP3.
The main output is a copy too: an M4B or as-delivered output is
`original`, an Opus output is `64k`, and an MP3 output takes its quality
from the `output.lame` settings, named after the bitrate the encoder
writes (it rounds `lame.bitrate_kbps` up to the next of those rates). A
copy may not repeat another or the main output.

Each acquire downloads the book once and makes every copy from that
download, main output first. When a library keeps more than one copy,
every MP3 or Opus copy is encoded at its own quality, so each copy holds
the audio its name says, unless the file is already that encoding at or
under the copy's bitrate (with one channel for a `-mono` copy): encoding
it again would only lose quality, so it's stored as it is. That holds
for a store's file, a branch's and a file dropped in an upload folder
alike. A library with only the main output keeps storing a store's MP3
or Opus file as delivered, rather than encoding lossy audio a second
time. A
book matched to Audible is encoded again only when Audible's chapter list
is laid onto it; when Audible has no chapters for it, the file is kept as
delivered too. Every destination receives each copy its
filter takes (see
[Choosing which books a destination takes](#choosing-which-books-a-destination-takes)).
For example, to send only the MP3 copy to a bucket a phone syncs from:

```sh
bookclerk plugins instances filter set <instance> --include format=mp3
```

The main output keeps the usual names. Every other copy goes under a
folder of its own at the top of the destination, named after the copy:
`mp3 64k-mono/Title [1a2b3c4d]/`. That folder name is short, so the
limits on path lengths shorten the book's own folders before it. If two
copies would still land in one folder (a destination template that
repeats a copy's name, or a path limit so tight it shortens two names
alike), the acquire stops with an error before it stores anything. A
path limit that shortens a part or chapter file's longer name further
than the planned folder is caught as the files are written instead: a
copy never writes a file where another copy of the same acquire wrote
one, on any destination, or where an earlier acquire recorded a file of
another copy the library makes, so that copy fails and is retried. A key
left by a copy the library no longer makes may be written again. Give
each destination one copy with filters
when a player scans the whole destination, so it doesn't see the book
twice.

With companion PDFs on (`output.download_pdf`), each destination gets
one PDF. The setting is per destination: the store's plugin downloads the PDF
when any destination keeps it, and the acquire writes it only to the destinations
that do. A destination that takes the main output keeps it beside the
main output, at the usual name. A destination that takes only extra
copies gets it beside the first of them, in that copy's folder:
`mp3 64k-mono/Title [1a2b3c4d]/Title.pdf`. The PDF the library records
for the title stays the main output's.

Each copy's files are recorded on the edition with the copy's format and
quality, beside the probe of each audio file (see
[Media](media.md)). The main output's file is the one the library records
as the title's storage key, and the only one offered to a branch that
asks for the library's copy.

A file can carry more than one audio stream, such as a second language
or a commentary track (see [What a stored file's row
says](media.md#what-a-stored-files-row-says)). An M4B copy made from an
MP4 delivery keeps every stream. An MP3 or Opus file holds one stream,
so those copies are made once per language, each from that language's
best stream (see [One file per language](#one-file-per-language)).

Not every delivery can be taken apart that way yet: a fragmented
download yields one stream, and an Ogg, Matroska or WebM file's streams
are not copied apart, so only its `original` copy keeps them all; every
other copy made from it is encoded from its default stream alone.
So when a store or a library delivers a file with several streams and
`output.copies` holds no `original` copy, the acquire also stores the
file as delivered, as an `original` copy in its own folder
(`original original/Title [1a2b3c4d]/`), on each destination whose
filter takes that copy, and logs that it did. A file with one stream is
not stored twice. When that copy failed on a destination, the next
acquire downloads from the store again rather than take another
destination's or a library's copy, which may keep only one stream.

### One file per language

When a delivered MP4 holds audio streams in more than one language, each
MP3, chapter-split MP3 or Opus copy is written once per language, from
that language's best stream: a reading before a commentary or an audio
description, then the file's default stream, then the highest stated
bitrate. A language only some parts of a multi-part book carry is not
written; when no language runs through every part, one copy is written
from each part's default stream, as a player would play the delivery. A
delivery whose streams are all one language (two qualities, say) gets
one file, from the best of them. When one language's file is stored and
another's fails, the copy stays pending on that destination and the next
acquire of the book writes every language again from the store's
delivery: no stored copy, this node's or another library's, is known to
keep every stream (an M4B packaged from several parts keeps each part's
first stream). The player offers the languages of such a copy as a choice
and plays the one language's files (see
[Books in several languages](playback.md#books-in-several-languages)).
A book whose recorded files show one language is filled
from a stored copy as any other: no file was written for one language of
several (see below), and an MP3, chapter-split MP3 or Opus copy whose
every file was read back with its language, or an `original` copy whose
every part holds one stream or names the language of each, holds that
language (an M4B alone can't show it).

`output.languages` narrows which languages are kept. It takes language
codes, comma-separated (`en`, `es-MX` and `spa` all work; at most 16).
Empty, the default, keeps every language. When the list names none of
the languages every part carries, the first language that runs through
every part is kept (the default stream's, when it does). A code matches
by its primary language: `es-MX` keeps any Spanish stream, whatever its
region. A part whose only stream names no language counts as carrying
every language, and goes into each language's copy as it is. Streams in an
Ogg, Matroska or WebM delivery are not yet copied apart: its `original`
copy keeps every stream, and an MP3, chapter-split MP3, Opus or M4B copy
made from it holds only its default stream, whatever this list says. A
player plays such a file's default stream too, with no language to pick.

On a [branch](branches.md#taking-a-copy-from-the-library), the same list is
sent with every request for the library's copy of a book: a library that
wrote its copy once per language hands over only the recording in the
first of those languages it holds, so a phone-sized branch fetches only
its patrons' language. When it holds none of them, or the list is empty,
it hands over the copy as it plays it, which may be in another language. Two copies are still compared by each file's
average bitrate, whatever languages it holds.

```sh
bookclerk config set output.languages "en,es"
```

Each file gets its language in its name, so two languages never share a
name: the naming templates' `<language>` tag renders the stream's
language (`es`), and when neither the folder template nor the file
template uses it, the file name ends with it (`Title (es).mp3`). A
stream that names no language reads as `und`. When only one language is
written, `<language>` is empty and names stay as they were. A name too
long for the destination (or for a filesystem's 255-byte names, even with
no limit set) is shortened before its language, never through it, so the
languages' files stay apart; a language that only a folder name too long
for a filesystem carries is added to the file name too. A name that ends up without its
language (a `<language>` tag inside a condition that is false for the
book, a code cut short by shortening, or one a replacement rule
rewrote) gains it at the end, as written. So that a
name always has room beside its language, `output.max_filename_length`
is either `0` (no limit) or at least 64; a smaller value is refused, and
one already stored reads as 64.

A file split by chapter keeps its chapter number the same way. When a
long title pushes the template's `<ch#>` out of a shortened name, or the
template has none, the name ends with the number instead (`Title - 12.m4b`,
or `Title - 12 (es).m4b` beside a language). Should two chapters of a book
still get one name, because their titles spell out numbers too, every
chapter file of the book ends with its number, so no two share a name.

Each file also carries its language in its tags (`TLAN` in an MP3, a
`LANGUAGE` comment in an Opus file), even with metadata fix-up off and
when only one language is kept. When more than one language is written,
the library also records on each file the language it was written in
(`und` for a stream that names none), and reads that record, never the
file's name or tags, to tell the languages apart: a chapter-split copy
kept as delivered, whose parts are tagged in different languages, stays
one copy of parts. The copy's primary file is its reference (for
chapter-split copies, the chapter file first by storage key), and that
reference is the first language written: the delivery's default
stream's, when every part carries it. A file recorded in another
language is that language's version, not a further part, so playback,
chapter checks and copy offers use only the reference's language, and
the edition's chapters are recorded from the first language's recording
alone.

Each copy stands on its own. When one fails, the acquire still makes the
others, and only the copy that failed is made again later, from the stored
main output where that has all of it (see [Several
destinations](#several-destinations)). The copies the destination already
holds are not written again.

> [!NOTE]
> Copies in `output.copies` are made when a book is acquired. A copy added
> to `output.copies` later is not made for books already stored; add it to
> those with a convert (see [Adding a copy to a stored book](#adding-a-copy-to-a-stored-book)).
> When a book no destination receives any copy of is acquired, the acquire
> fails at once with "no destination accepts this book".

### Adding a copy to a stored book

An administrator can add one more copy to a book the library already
stores, without downloading it from the store again:

1. Open the book in **Library**.
2. Under **Convert**, pick a copy, such as **MP3, 64 kbit/s mono**. Opus
   copies are listed after ticking **Advanced formats**.
3. Select **Convert**.

From the command line, name the copy with `--to`; without it, the copy is
an MP3 at the `output.lame` settings:

```sh
bookclerk library convert --to mp3:64k-mono <book>
```

The web API takes the same request as `POST /api/library/convert`.

A convert runs as a job on a host that may store files. It makes the copy
from the stored copy closest to the store's audio: one kept as delivered
or as an M4B first, then the main output, then the copy on the primary
destination. The new copy goes beside the original, under its own folder
(`mp3 64k-mono/Title [1a2b3c4d]/`), to every destination whose filter
takes it, and is recorded on the edition as that copy. The title's
storage key stays the main output's. No companion PDF is written for it.

A convert of a copy the book already has does nothing, unless
**Make it again if it exists** (`--force`) is ticked. A convert refuses
`original` copies and the main output's own copy, which only an acquire
makes, and a book that is not stored yet. A convert never writes over
another file of the book: if a tight path limit would put the new copy
where another copy, or audio a branch uploaded, already is, the convert
fails.

## Upgrading to better files

A store sometimes offers a better file than the one a book was first
downloaded in: a higher bitrate, or a better codec. With
`library.upgrade_quality` on, the daemon looks for those once a day and
downloads them again.

```sh
bookclerk config set library.upgrade_quality true
bookclerk config set library.upgrade_daily_limit 5
```

The same switch is **Replace a book when a better file comes out** in
**Settings → Getting books**. It is off by default.

Once a day for each store account, the daemon:

1. walks the account's downloaded books, up to 512 of them, starting
   where the last day's check stopped;
2. asks the store which file the account would download for each today,
   without downloading anything;
3. compares that with the original copy the library holds (the
   `original` quality copy's codec, AAC profile and bitrate, from its
   [probe](media.md#what-a-stored-files-row-says); when the store's
   files are kept as delivered, in an `original` copy, only they count,
   since a packaged copy may hold just one of their streams). A file with several
   audio streams is judged by its stream in the title's language (the
   default stream when the store names none or no stream reads in it),
   at that stream's own bitrate, never by the file's average, which counts every stream;
4. queues a forced download of each book that would get a better file,
   at most `library.upgrade_daily_limit` per account (1 to 100,
   default 5).

An offer is better when:

| Held file | Offer that wins |
| --- | --- |
| Lossy | A lossless file (FLAC or ALAC), at any bitrate |
| MP3 | AAC, Vorbis, xHE-AAC or Opus at the same bitrate or higher |
| AAC-LC, HE-AAC or Vorbis | xHE-AAC or Opus at the same bitrate or higher |
| Any lossy codec | The same class of codec at 1.15 times the bitrate or more |
| Lossless | Nothing |

A file or an offer whose bitrate is unknown is never an upgrade, and
neither is a Dolby (E-AC-3 or AC-4) stream on either side. Only books
this account downloaded are compared, not a sibling account's copy or an
upload.

The download follows the account's [download pace](../internals/jobs.md#download-pacing),
like auto-acquire. The new file replaces the held one, and the library's
other copies are made again from it (see
[Keeping several copies](#keeping-several-copies)). When the store asks
the daemon to slow down, that account is left alone until the next day.

Only stores that can say what they would deliver take part. Audible
does (see [Stores](stores.md)); a store that can't is skipped.

## Several destinations

An acquire writes to every destination that takes the book at the same
time:

1. Each destination's write is tried up to three times.
2. The acquire succeeds when one destination holds the complete files of
   one copy: the main output, or another one in `output.copies` when the
   main output failed everywhere. It fails only when nothing was stored.
3. Bookclerk records each copy of the edition on each destination, and
   each language of a copy made once per language, as **stored**,
   **pending** (the write failed or the destination was unavailable) or
   **failed** (that copy failed 8 times in a row).
4. A pending copy is retried in the background, 5 minutes after it
   failed, then with the delay doubling each time, up to a day. Every few
   minutes the daemon queues an acquire for each edition with a retry
   due on a destination it has deployed, which writes the pending copies
   and leaves alone every copy that is stored. A book whose main output
   was pending is recorded at the main output once that is stored. An
   acquire of one title tries its
   pending copies at once, without waiting for the delay. A retry that
   fails counts as an attempt on the copy, and the title stays acquired
   from the destinations that hold it. A title only a branch shares gets
   its missing copy the same way, always from the stored one.
5. A destination that cannot be listed when an acquire run starts sits
   that run out. The titles go to the destinations that answer, and the
   run clears nothing as missing and moves no files, since a title it
   cannot see may be on the destination that did not answer. Each title
   the run acquires gets a pending copy there, so the background retry
   writes it once the destination answers. The run fails only when no
   destination answers.

An acquire run also visits an edition that is already acquired when a
destination that takes it has no copy at all: one deployed after the
acquire, or one whose filter took the edition later. A failed copy is
left for you: other acquires of the edition don't write it. A
[fill](#filling-a-destination-added-later) tries it again from a stored
copy, and a forced acquire of the title (`bookclerk library acquire
--force`) from a new download.

> [!NOTE]
> Editions acquired before copies were recorded get their copies from
> the audio files the acquire recorded on each destination
> (`edition_files`), the first time an acquire run looks at them.

When some destinations already have a title and others don't,
`output.multi_destination` decides what an acquire does:

| Policy | What happens |
| --- | --- |
| `sync_missing` (default) | Copies from a destination that has the title to those that don't, without downloading again ([details below](#copying-to-the-destinations-missing-a-title)) |
| `refetch_missing` | Downloads and encodes again, and writes only the missing copies |
| `refetch_all` | Downloads and encodes again, and writes every copy to every destination. When every destination has the title and only lacks one of its copies, only that copy is written |

```toml
[output]
multi_destination = "sync_missing"
```

### Copying to the destinations missing a title

With `sync_missing`, how a destination that lacks the title is filled
depends on what is stored and what the destination keeps:

- A title stored as one audio file is copied as it is: only the audio
  file moves, so a cover or record the destination keeps is not copied.
  The file is recorded as the main output's copy, and one that would land
  on a file of another copy of the title is refused.
- A title stored in parts, or bound for a destination that also takes
  another copy (`output.copies`) or keeps the catalog record
  (`save_metadata_json`), goes through the acquire from the stored copy.
  That makes the other copy and carries the record and the cover.
- A destination whose copy rules refuse the main output's copy but take
  another copy gets that copy the same way. One that refuses every copy
  gets nothing.
- A companion PDF the stored copy lacks is then downloaded on its own,
  for the filled destinations that keep it, beside the copy each one
  took.

The title is downloaded from the store again for the destinations
missing it when:

- no destination holds the main output, so there is no stored copy to
  make the others from;
- one of them keeps clips (`download_clips_bookmarks`), which come only
  from the store, and the store plugin can't hand them back
  [without the audio](#store-records-and-clips);
- it goes through the acquire, keeps the cover, and no destination that
  holds the title stores one; or keeps the catalog record, no one
  destination stores all of what it keeps, and the plugin can't hand
  back the record without the audio;
- the order of its stored parts isn't known: Bookclerk recorded none when
  it wrote them, and their names don't number them (part titles with no
  number say nothing of the order);
- the stored copy's audio doesn't package for the output;
- it is a plain multi-part download, which is not matched on a
  destination by name.

Some runs can't ask the store: a [fill](#filling-a-destination-added-later),
the one that fills your destinations while a branch downloads for the
library, and any run for a title whose store
ended your access to it, such as one from a lapsed membership. Such a run
gives the destination the audio from a stored copy, with the record and
cover that copy has, and leaves out the ones it lacks. When several
destinations hold the title, the copy with the most of what is wanted is
used. The exception is a destination still owed the `original` copy of a
file with several audio streams (see [Keeping several
copies](#keeping-several-copies)): it waits for a run that can ask the
store, unless the store ended your access, since then there is no other
delivery to wait for.

### Filling a destination added later

A destination added after books were delivered, or one whose filter now
takes more books, starts without them. An administrator can fill it from
the books other destinations hold, without a download. A fill never starts
by itself.

In the web app, choose **Fill destinations** in **Activity**, or **Copy
them** on a storage plugin's page in **Settings → Plugins**. Both ask first,
fill every destination of the library, and show the copying in
**Activity**. **Copy them** waits until the plugin runs, and a drop folder
has none. An Administrator whose **Scan and acquire library-wide** switch is
off fills only from their own store accounts.

From the command line:

```sh
bookclerk library fill
```

Name books to fill only those (`bookclerk library fill <book>`), or a
store account with `--account`. The web API takes the same request as
`POST /api/library/fill`.

The fill runs as one job on a host that has the library's destinations:

- It visits every stored book a destination lacks, the library's own and
  the ones only a branch shares, and leaves books that still wait for
  their download alone. Naming an account leaves out the branches' books.
- It copies as described [above](#copying-to-the-destinations-missing-a-title),
  whatever `output.multi_destination` says, overwrites nothing and never
  asks a store. The record and cover come from the stored copy; clips,
  and a companion PDF the stored copy lacks, wait for an acquire.
- It works through the library a book at a time. Downloads and other jobs
  get their turn in between, and after a restart it goes on where it was.
- It also makes copies again that failed for good or wait for a retry. A
  copy whose file [went missing](#noticing-changes-made-outside-bookclerk)
  is left as `output.missing_files` left it, unless you name the book.
- A destination whose filter no longer takes a book still serves as the
  source of its copy, so changing the filters and filling moves nothing out
  of reach. Nothing is written there.
- It gives a destination only copies the library makes now and its filter
  takes. A failed copy in a format since dropped from `output.copies` is
  passed over.
- It looks for a book on a destination by its recorded and planned names,
  without listing the destination. A file someone else put there under
  another name is not noticed, and the book is copied beside it.
- A book it could not copy is left as it was: it stays downloaded where it
  is, and the fill schedules no download for it. A copy that already waited
  for a retry keeps waiting, and an acquire run may still download it. The
  job ends as failed with how many there are. Run the fill again to try them
  again. A destination that did not answer is named the same way.
- A copy only the store can bring, such as a book's other languages or the
  extra copy of the store's own file, is left as it is and counts as not
  copied. The book's other copies are still made.
- A destination you add while it runs is filled too, when the host running
  the fill has it. When hosts with different destinations took turns at the
  fill, the one that ends it names the destinations it could not finish.

An acquire run gives a destination the books it lacks too, so with
`library.auto_acquire` on, the library's own books get there without a
fill. That run also downloads what is waiting.

> [!NOTE]
> A fill copies the audio of the whole library to a new destination. On
> metered storage or a slow uplink, set the destination's filter first.

## Noticing changes made outside Bookclerk

Other programs change destinations too: a file manager renames a folder,
a sync client removes a book, a person copies files into the bucket.
Every few minutes each host checks the destinations it has deployed (one
host per destination at a time), and Bookclerk keeps the last state it
saw of every file there.

Each destination is followed in one of two ways:

- **A change feed**, when the destination has one turned on: the
  [folder watch](#watching-the-folder) on a local disk, or the
  [bucket's notification queue](#following-changes-in-the-bucket) on
  Amazon S3, the [Cloudflare Queue](#following-changes-in-an-r2-bucket)
  on R2, or [event notifications](#following-changes-in-a-b2-bucket) on
  B2. Bookclerk reads what changed since its last check, so
  changes show up within about five minutes.
- **A listing**, which every destination has: Bookclerk lists every file
  and compares the list with the last one. It runs every 6 hours, or once
  a day while the destination's feed is healthy. When the feed fails or
  says it may have missed changes, a listing runs at once and the feed
  takes over again after it. A destination with no feed turned on is
  listed every 6 hours and not in between. A long listing continues where
  it stopped on the next check, even after a restart.

When a feed reports a file removed, Bookclerk checks the destination
before it believes it, so a file written again under the same key after
the removal keeps its copy.

When the edition's audio was moved to another key on the same
destination that Bookclerk already recorded, the copy follows the file.
When a file a stored copy needs is gone, `output.missing_files` decides
what happens to that copy; the edition's other copies on the destination
stay as they are:

| Value | What happens |
| --- | --- |
| `mark_missing` (default) | The copy is marked **missing** and nothing writes it again on its own. While another destination still holds the book, it stays downloaded there. Once no destination holds it, the book shows as not downloaded, so a member can ask for it again. An acquire of the whole library (or with `library.auto_acquire` on) leaves it out; an acquire of that title, or a forced one, gets it again |
| `restore` | The copy turns **pending**, and the background retry writes it again (see [Several destinations](#several-destinations)) |

```sh
bookclerk config set output.missing_files restore
```

Change it in **Settings → Files and names** too. A missing copy on a destination
while the book is still downloaded elsewhere is written again by a forced
acquire of the title (`bookclerk library acquire --force`), like a failed
copy.

> [!NOTE]
> A listing that misses more than a fifth of the files Bookclerk knew of
> before it started (and more than 10), or more than a fifth of the books
> it has stored there (and more than 10), more likely failed partway,
> with a wrong prefix, a missing permission or an unmounted disk, than saw
> the files really go. Bookclerk keeps those files and copies as they
> were, and **Settings → Plugins** shows **Could not list files** on the
> destination, with the reason under its name. A listing that fails outright
> shows the same. Fix the cause, and the next listing applies what it finds.
> Up to 10 missing files always follow `output.missing_files`, so a
> destination with only a few books never stays stuck behind the guard.

**Settings → Plugins** says beside a destination when it **Missed some
changes**, is **Not seeing changes** or **Could not list files**. Open the
destination for how it follows outside changes, the number of files, the
last and next listing, and any error. The same fields are the instance's
`storage_sync` in the web API.

## Naming

Bookclerk names files with Libation's NamingTemplate engine
(`bookclerk-naming`). Pick a profile, and override it with templates if
you need to:

```toml
[output]
naming_profile = "audiobookshelf"
# folder_template = "<first author>/<title short>"
# file_template = "<title> [<call number>]"
```

| Profile | Layout |
| --- | --- |
| `audiobookshelf` (default) | `Author/Series/1 - Title/Title [call number].m4b`, or `Author/Title/Title [call number].m4b` outside a series, which Audiobookshelf scans as author, series and book |
| `classic` | Libation's desktop defaults with the call number added: `<title short> [<id>] [<call number>]` |

Each destination can override the naming too, with its own
`naming_profile`, `folder_template`, `file_template` and
`chapter_file_template` settings. That lets S3 keys differ from the
local folder tree.

To see the profiles and tags, and to preview a book's path:

```sh
bookclerk config template profiles
bookclerk config template tags
bookclerk config template preview <asin>
```

Replace `<asin>` with a book's ASIN.

### The call number

Every template set must include `<call number>`: in the folder template,
or in both the file and the chapter file templates. The tag must be
written for every book, so a `<call number>` inside any condition
(`<has series->…<-has>`, or `<!has series->…<-has>`) doesn't count. It is a short id for the
edition, such as `1a2b3c4d`, so two editions of a book (an abridged and an
unabridged recording, two narrators' readings) never share a path, while
every store's copy of the same edition does.

The id is eight lower-case letters and digits (Crockford base32, so never
`i`, `l`, `o` or `u`). It is worked out from the store listing that first
brought the edition into the library: its store, marketplace and product
id. Two libraries, or one library rebuilt from a fresh scan, that see the
same listing first give the edition the same id, so its files keep their
names.

The `audiobookshelf` profile puts the id in the file names rather than the
folder, because Audiobookshelf reads a bracketed value in a folder name as
an ASIN. When a book is saved as its separate source tracks, each track's
name carries the id with its track number, such as `hd4j63pc-p002`, so two
tracks with the same title never share a name.

Bookclerk refuses to save naming settings without it. A destination's own
naming overrides are checked when a book is acquired: an acquire whose
templates lack the tag stops before downloading anything and names the
destination to fix. The store product id (`<id>`, `<asin>`) doesn't count,
because the same edition bought from two stores has two product ids, and
not every book has an ISBN or ASIN.

A title long enough to push the call number out of a name is shortened
instead: the file name then ends with the call number, before a chapter's
number and a copy's language.

Two editions could still, very rarely, share a call number. An acquire
whose planned name already belongs to another edition in the library, on
any destination, stops before it downloads or writes anything. Names that
differ only in letter case or in how an accent is encoded count as the
same name, whatever the destination does, since many volumes keep them as
one file.

Files you already have keep their names: storage matching marks them
acquired where they are, whether or not their path has a call number.

Copies of one edition on several accounts (the same book bought twice)
share their files. The edition is downloaded once, and every account's
copy is marked acquired at its path once each destination holds it.

**Path sanitization** chooses which characters the templates replace
before a name reaches any destination. `auto`, the default, replaces only
what no key can hold (`/` inside a name, and control characters) and leaves
the rest to each destination ([Keys each destination stores](#keys-each-destination-stores)).
Set `output.path_sanitization` to `windows`, `posix`, `s3` or `none` to
apply that set everywhere instead, or list your own
`output.replacement_characters`. Whatever the set, a `/` or `\` in a title or an
author never makes a folder, and a name of nothing but dots and spaces is
left out.

## Formats and sidecars

```toml
[output]
format = "enriched_m4b"   # single_mp3 | split_mp3_by_chapter | opus | none
copies = []               # extra copies, see "Keeping several copies"
languages = []            # languages kept, see "One file per language"
keep_codec_in_m4b = false # see "Keeping unusual audio in M4B"
download_cover = true
download_pdf = true
create_cue = true
fixup_metadata = true
save_chapter_json = true
cover_size = "500"        # 500 | 1215 | native
chapter_layout = "tree"   # tree | flat
save_metadata_json = false
download_clips_bookmarks = false
```

### Store records and clips

`save_metadata_json` stores the store's catalog record of the book beside
its audio as `<name>.metadata.json`, and `download_clips_bookmarks`
stores your clips, notes and bookmarks for it as `<name>.clips.json`.
Bookclerk stores each file as the store plugin hands it back and never
reads it. Only a store plugin that keeps such records sends them; today
that is Audible, whose catalog record is the library item Libation saves
under the same name.

The records come from the store with the audio, so each destination decides
for itself: a destination that asks for a record gets it even when the
primary destination does not. A destination filled later from a copy on
another destination (`multi_destination = "sync_missing"`) gets the catalog
record from that copy when a destination stores one beside the title, and
asks the store for it when none does. Clips never come from a copy, so it
always asks the store for those.

Asking for the records doesn't download the book again when the store
plugin can hand them back on their own, as Audible's can. The audio is
copied first, then the store is asked once, which counts as one download
toward the account's daily pace. If the store doesn't answer, the book
stays stored without the records and Bookclerk logs why; downloading it
again (`--force`) asks for them again. With a plugin that can't, the book
is downloaded from the store again. When the store can't be asked, it
[gets what the copy has](#copying-to-the-destinations-missing-a-title).

> [!NOTE]
> These `[output]` settings live in the library database, as the
> `core.output` document. The TOML table only seeds it on the first
> enrollment. After that, change them with
> `bookclerk config set output.<key> <value>`, in **Settings → Files and names**,
> or with `PATCH /api/settings`.

Every host applies a new revision at its next configuration wakeup. See
[Configuration](configuration.md#output-shared).

If a sidecar file fails, Bookclerk logs it and still keeps the audio.

> [!NOTE]
> Bookclerk never keeps the encrypted file a store sends. Audible's
> downloads play only with their keys, which Bookclerk does not store, so
> there is no setting for it, and a Libation `RetainAaxFile` setting is
> not imported.

### Keeping unusual audio in M4B

An M4B normally holds AAC audio, which every audiobook player plays. When
a store delivers Opus, FLAC, ALAC, E-AC-3 or AC-4 audio, Bookclerk
re-encodes it to AAC for the M4B. AC-4 is kept as it is whatever this
setting says, because Bookclerk has no decoder for it. The advanced setting
`output.keep_codec_in_m4b` (off by default; **Settings → Files and names →
Keep unusual audio as it is in M4B**) keeps that audio unchanged inside the
M4B instead, with its own sample entry, tags and chapters:

```sh
bookclerk config set output.keep_codec_in_m4b true
```

Keeping it saves an encode and keeps the delivered audio bit for bit, but
some players and devices cannot play these codecs inside an M4B. When a
book's parts differ in codec, sample rate or channels, they are still
encoded to AAC.

With `fixup_metadata` on, an M4B also records which Bookclerk version
tagged it, in the freeform item `----:app.bookclerk:TOOL`.

`fixup_metadata` also embeds the chapters: as a chapter track in an M4B,
and as ID3 `CHAP` frames listed by one `CTOC` frame in a single MP3, which
Audiobookshelf and most players read. Each chapter ends where the next one
starts and the last ends with the audio. A file that already carries
chapters keeps them, unless Bookclerk overlays Audible's chapter list on a
book from another store.

Audible's own options (Widevine, xHE-AAC, trimming its intro and outro)
are settings of the Audible plugin: see
[Other Audible options](stores.md#other-audible-options).

## Next steps

- [Managing plugins](plugins.md): deploy, configure and update plugins.
- [Configuration](configuration.md): every shared setting.
- [Backups, updates, import and export](backups.md): keep a copy of the
  library database.
