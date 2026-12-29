# Drop folders

A **drop folder** is a folder Bookclerk watches. Copy a book into it, and
once the files stop changing, Bookclerk adds the book to the library and
can move the files out of the way. It is the hands-off twin of uploading a
book in the web app: both go through the same ingest job, so a dropped
book is matched, tagged and stored exactly like an uploaded one, and its
missing details are looked up afterwards the same way (see
[Uploads](uploads.md)).

Any storage plugin instance can be a drop folder: a local folder (`local`),
a mounted share, or an S3 prefix (`s3`). A drop folder is never a
destination: acquired books are not written into it.

## How it works

1. You copy files into the folder. Each top-level entry is one **item**: a
   single file (`Dune.m4b`) or a folder of files (`Dune/01.mp3`,
   `Dune/02.mp3`, `Dune/cover.jpg`). Disc folders inside it, such as
   `Dune/CD1` and `Dune/CD2`, are one book (see
   [Disc folders](uploads.md#disc-folders)). Keep them in a folder for the
   book: `CD1` and `CD2` at the top of the drop folder are two items, so
   they become two books.
2. Bookclerk lists the folder every `scan_interval_seconds` (5 minutes by
   default), and sooner when the storage plugin reports a change (the
   local plugin's watcher, or the S3 plugin's queue feed).
3. An item is ready once none of its files has changed for
   `settle_seconds` (one minute by default). A file still being copied
   keeps changing size or modification time, so it keeps waiting. Partial
   downloads (`*.part`, `*.crdownload`, `*.tmp` and similar) are ignored.
4. Bookclerk hands the ready item to the ingest job as one batch, the
   same job an [upload](uploads.md) runs. The job copies the files from the
   folder, checks that they still have the size that settled, and adds the
   book. A read that breaks partway, as a network share or S3 prefix can,
   picks up where it stopped, up to three times, before that file fails.
   A resumed read must come from the same version of the file (its version
   id or ETag); a file replaced in between fails as `intake_changed`, and
   on storage that reports no version the read starts over instead. Files
   it does not keep, such as a stray `.exe`, are refused on their own
   without failing the book.
5. When the batch ends, the item is moved to `_imported/<date>/` (the
   default, with the date in UTC), deleted, or left where it is. An item
   that could not be added, or with a file that failed to store, goes to
   `_failed/`, with a `<item>.bookclerk-error.txt` note beside it saying
   why (for example `intake_changed` when a file was still growing). A
   note never replaces a file already there; the next free name
   (`<item>.bookclerk-error-2.txt`, …) is used. An item whose files changed
   while it was being added stays where it is and settles again.

Bucket drop folders move or delete files only when the service itself can
remove just the version Bookclerk listed:

| Storage | What happens after ingest |
| --- | --- |
| Backblaze B2 (`b2`) | Moves or deletes the listed file version. |
| Amazon S3 (`s3`) | Moves or deletes, with the listed ETag as the condition on the delete. |
| S3-compatible service (`s3` with an `endpoint`) | The same, if the service passes a check; otherwise files stay in place. |
| Cloudflare R2 (`r2`) | Files stay in place: R2 documents no conditional delete. The plugin checks for one, so this changes by itself if R2 adds it. |

On Amazon S3, a file uploaded again under the same name while the first one
was being added is never deleted or moved: S3 refuses the delete because the
ETag no longer matches, and the new file settles and is added on its own.
The key needs `s3:GetObject` as well as `s3:DeleteObject`. In a bucket with
versioning on, a removed file becomes a noncurrent version, which a
lifecycle rule can expire.

The check for other services uses a scratch object in the hidden
`.bookclerk-probe/` folder under the instance's prefix. The service must
keep the object when the ETag differs and remove it when the ETag matches.
Bookclerk asks once, and again after the instance's settings change or
Bookclerk restarts. While the service fails the check, Bookclerk treats the
folder as `leave`, whatever its move, delete and prune settings say, for
failed imports too. A plugin that does not declare a version-checked delete
gets the same treatment.

The B2 plugin uses the immutable
B2 file version ID. A newer upload to the same key stays in the bucket.
If an older upload, copy, or unfinished large file exists under that key,
B2 cleanup keeps the listed version too. Removing it could make older
content visible to the drop folder again. Bookclerk records the cleanup
failure and skips the retained item until its signature changes. If the
provider cannot confirm removal, Bookclerk records both possible
memberships. An unchanged group stays skipped whether that file remained
or was deleted. A new or replaced file can settle and be ingested again.
Older daemons cannot read an unconfirmed removal record. Upgrade the nodes
that poll the same drop folder together.
A move reads the listed version and verifies the copy before removing the
source. A file with no usable identity stays in place.

For a local drop folder on one filesystem, Bookclerk claims the selected file
and its metadata in a private directory beside the source. It then renames
each claimed file into the archive. Cleanup preserves uploads arriving under
the original names. Local drop-folder moves also preserve existing archive
files. A local `delete`, and pruning of old `_imported/` days, claim the
listed file and its metadata the same way and unlink them only after
checking they are still the listed file, so a newer upload under the same
name is never deleted.

On a network or FUSE mount a rename cannot prove which file it claimed, so
a local `delete` or prune there checks the open file against its name right
before unlinking it instead. That still keeps a file that was replaced
before the check, but a replacement in the instant between the check and
the unlink can be deleted.

If the archive is on another mount, the filesystem is remote, or the
filesystem lacks the required rename operation, Bookclerk copies the opened
file and metadata to vacant archive names. It verifies the copied size,
checksum, and published file identities. When the archive copy holds
exactly the listed bytes, Bookclerk then removes the source the way a local
`delete` does on that filesystem, which completes the move. Otherwise it
reports a cleanup conflict and keeps the source. Check both locations before
removing a retained file, including when a conflict leaves only part of an
archive.

If the process stops during a same-filesystem move, look beside the source
for `.bookclerk-move-*/<original-filename>` and its
`.bookclerk-meta.json` companion. A restore collision also records the
recovery directory in the error. Stop writers, compare the source,
archive and recovery files, then restore each missing file to its vacant
original name. If a newer upload occupies the name, recover the held
file under a separate name. Remove the recovery directory once you have
verified the files. Listings and the local watcher skip these directories.

Bookclerk records that an item is being moved or deleted before it
touches the first file, and records what is left before each further
file. If one file cannot be moved or deleted, or Bookclerk stops partway,
the files already moved stay moved and the rest stay in place. Bookclerk
records why and tries the rest again later: after one minute, then twice
as long after each failed try, up to six hours. A failed item's
`_failed/` note is written once. Files left behind are never added again
on their own; if they change, they are a new item and settle again.

If the job could not be queued (for example, the queue is full) or
Bookclerk stopped before the batch was created, the item's files are left
alone and it settles again, then is handed off once more. An item is never
handed to two batches at once.

> [!NOTE]
> Bookclerk never matches a dropped book by its title alone. A book whose
> files carry no ASIN, ISBN or other strong identifier is still added and
> playable, as `needs_review`, and waits for an Administrator to confirm
> which edition it is (see
> [Review uploaded books](uploads.md#review-uploaded-books)).

Files and folders whose names start with a dot, and the `_imported` and
`_failed` folders at the top of the drop folder, are always skipped.

## Who holds a dropped book

Every dropped book gets a patron holding, as an uploaded book does. The
folder's `attribute_to` setting says whose:

- `owner` (the default): one patron, named by user id with `--patron`,
  holds everything the folder adds.
- `subfolder`: each top-level folder is a patron's username, and holds that
  patron's books (`alice/Dune.m4b`, `bob/Emma/01.mp3`). An item under a
  name that matches nobody waits until an Administrator creates that
  patron or moves the files.

## Set up a drop folder

Only an instance of a storage plugin (one whose `plugin.toml` declares
the `output` family) can be a drop folder; Bookclerk refuses drop folder
settings for any other instance. A storage instance's role changes only
while the instance is deployed nowhere, and a running plugin follows the
stored role from the next pass on, without a restart.

1. Create a storage instance for the folder, for example a second `local`
   instance:

   ```bash
   bookclerk plugins instances create local --name "Drop folder"
   bookclerk plugins config set <instance-id> root /srv/audiobooks/drop
   ```

2. Make it a drop folder. `--patron` takes the user id of the patron who
   holds what it adds:

   ```bash
   bookclerk plugins instances intake set <instance-id> --patron 1
   ```

   The patron must be an active user.

   Or, for one subfolder per patron:

   ```bash
   bookclerk plugins instances intake set <instance-id> --subfolder
   ```

3. Deploy it on the node that can see the folder:

   ```bash
   bookclerk plugins deploy <instance-id> --node <node-id>
   ```

To check the settings, run `bookclerk plugins instances intake get
<instance-id>`. To turn the drop folder back into a destination, undeploy
it, then run `bookclerk plugins instances intake clear <instance-id>`.

The web API has the same three operations on
`/api/config/plugin-instances/{id}/intake` (`GET`, `PUT` with the settings,
`DELETE`). They are operator routes: the operator token, or an Owner who
has elevated, can call them (see
[Owners and elevation](sign-in.md#owners-and-elevation)).

## Settings

The settings of a drop folder that is already one can change at any time,
deployed or not; Bookclerk reads them on every pass. Options left out of
`intake set` keep their current value. `intake set` applies only if nobody
changed the settings since it read them; otherwise it stops and asks you
to run it again.

| Setting | CLI option | Default | Meaning |
| --- | --- | --- | --- |
| `settle_seconds` | `--settle-seconds` | `60` | How long an item must stay unchanged before it is added (5 to 86400). Raise it for slow network copies. |
| `scan_interval_seconds` | `--scan-interval-seconds` | `300` | Time between two full listings (30 to 86400). Change events only make a pass come sooner. |
| `after_ingest` | `--after-ingest` | `move` | `move` to `_imported/<date>/`, `delete`, or `leave`. With `leave`, Bookclerk remembers the item and adds it again only if its files change. |
| `attribute_to` | `--patron` / `--subfolder` | `owner` | Who holds the books; see [Who holds a dropped book](#who-holds-a-dropped-book). |
| `patron` | `--patron` | none | The holding patron's user id. Required for `owner`, refused for `subfolder`. |
| `ignore` | `--ignore` (repeatable), `--clear-ignore` | none | Extra file name patterns to skip, with `*` and `?`, matched without regard to case (up to 64). `--clear-ignore` removes them all. Written out, the settings may take at most 12 KiB, which only patterns full of `"` come near. |
| `prune_imported_days` | `--prune-imported-days`, `--no-prune` | off | With `move`, delete `_imported/` day folders older than this many days (1 to 3650). Checked at most once an hour. `--no-prune` turns it off, and can go with `--after-ingest leave` in the same command. |

> [!NOTE]
> `delete` removes the files from the drop folder only after the book is
> stored in every destination, and only on storage that can delete a listed
> version (see [How it works](#how-it-works)); elsewhere it acts as `leave`.
> Keep `move` if the drop folder is your only copy until you have checked
> the result.

## Next steps

- [Output and destinations reference](output.md): where added books are
  stored.
- [Managing plugins](plugins.md#instances): create, configure and deploy
  plugin instances.
