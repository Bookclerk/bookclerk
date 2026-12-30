# Node API and the live socket

The wire protocols between the hosts of one library, and between the web app
and its daemon. Setting up branches (including shared branches) is in
[Libraries and branches](../server/branches.md); the decision
record is the [control-plane ADR](../adr/control-plane.md).

## The node API

All of it is under `/api/node/v1/`, outside the browser session and
operator-auth layers, and every request first passes the transport policy.

| Route | Purpose |
| --- | --- |
| `GET info` | The library: `{library_id, library_name, origin, transport, enrollment, spki_fingerprint?, library_key, software_version, ancestry}` |
| `POST enroll` | Redeem an invite: `{link_id, sig, sign_pk, box_pk, software_version}` → `{library_id, node_id, sig}` (see [The library key](#the-library-key)) |
| `POST enroll/oauth` | Redeem an approved sign-in: `{code, code_verifier, redirect_uri, sign_pk, box_pk, branch_name, software_version, connection?}` → `{library_id, node_id, sig}`; for `connection: "shared_branch"` also `{connection, bootstrap}` (sealed to `box_pk`); for a branch whose user chose to bring their store connections, also `accounts`, the user's shareable store accounts and secrets sealed to `box_pk` |
| `GET connect` | The node socket (WebSocket, subprotocol `bookclerk-node.v1`) |
| `GET artifacts/{sha256}` | An owner plugin archive, for a request signed `Authorization: Bookclerk-Node <node_id> <issued_at> <sig>` |
| `PUT uploads/{id}/files/{n}`, `POST uploads/{id}/commit` | The files of a copy offer (see [The upload endpoint](../server/branches.md#the-upload-endpoint)) |

One route sits beside the node API, under `/api/copies/v1/`, with the same
transport policy and its own bearer token:

| Route | Purpose |
| --- | --- |
| `GET /api/copies/v1/{copy_id}/files/{n}` | One file of a copy the library granted, for `Authorization: Bookclerk-Copy <token>`. A branch gets the token from `copy.grant` on the node socket, a clerk from `copy.grant` on [the clerk socket](../server/sign-in.md#the-clerk-socket) (see [Taking a copy from the library](../server/branches.md#taking-a-copy-from-the-library)) |

**Handshake.** `hello {node_id, incarnation, nonce, software_version, resume}` →
`challenge {nonce, library_id}` → `auth {sig}` (Ed25519 over the library,
node, incarnation, nonce and the owner's canonical origin, so a signature
relayed through another server fails) → `welcome {node_id, library_id,
box_key, sig}`. The host checks `sig` with the library key it keeps, and
closes with 4400 when it does not verify. An unknown node or a bad
signature closes with 4401, a revoked node with 4403, a newer connection
for the same node supersedes the old one with 4409, and a binary or
malformed frame closes with 4400. When the owner closes a session after
the handshake, it keeps reading after its close frame, and drops what it
reads, until the host's close (at most 5 s):
a socket closed with input still unread is reset, and the reset would
discard the last answer and the close before the host reads them.

**Frames** are JSON text, `{"v":1, "id", "type", ...}`, at most 1 MiB; a
request is answered by a frame with the same `id`. Both sides ping every
20 s and close after 60 s without a frame.
The owner takes a host's frames no faster than its allowance: 400 at once,
then 50 a second (100, then 10 a second, on the clerk socket). A host over
it is slowed down, never refused or closed: its next frame waits unread.

| Host → owner | Owner answers |
| --- | --- |
| `heartbeat` | `ok` (capacity and use land in `node_status`; a branch's optional `budget_cpu_millicores` and `budget_memory_bytes` cap the library's budget for it) |
| `claim {filter: {kinds, plugins, scope?}}` | `work` (job, lease, fence, sealed secrets, `for_node_owner` on the job when all its accounts are the node owner's, for a scan `scan_tokens`: the owner's sync token per handed account whose last complete pass is under 7 days old, `refresh_kept_elsewhere`: the handed accounts a branch other than this node keeps, which its guest must not refresh, `account_permissions`: the [outside services](../server/stores.md#outside-services) each handed account's owner allows (`account_id`, `permission`, `service`), without which its guest uses no such service, and `trace_parent`: the W3C `traceparent` the job was queued under, which the branch's run of it continues) or `none {retry_after_secs}` |
| `renew` | `renewed`, or `lost` when the fence is gone |
| `complete`, `fail`, `release {reason}` | `ok`, or `lost`. An acquire's `complete` is answered `error` `refused` `titles_remaining` while the library finds a title of the job not yet acquired. A `fail` with the error kind `refresh_kept_elsewhere` (its guest refused an expired sign-in the work frame flagged) asks the keeper of each such account handed with the job to refresh it. One with `account_permission_needed` (its guest needed an outside service) carries `account_permission` (`account_id`, `permission`, `service`) and puts the question to the owner of that account, once the library has checked that the account was handed with the job and both names are well formed. One with `store_sign_in_refused` (the store turned down a handed account's saved sign-in) makes the alert for a failed scan ask for a new sign-in. A `release` gives the job back unrun without spending an attempt; whether its claim was a resume is the owner's record (`resumed_generation` on the job), not the branch's word |
| `deployments.list {after?}` | `deployments {items, next?}`: one page of what targets this node, with versions and the requested grant, in deployment-id order after `after`, as many entries as fit a frame. The branch asks again with `after = next` until `next` is absent. An entry too large for any frame is left out (and logged on the owner) |
| `instance.config` | `CONFIG`, and `SECRETS` sealed to the node only for a node trusted with every job |
| `observation` | `ok` (`materialized` or `error` for its own deployments) |
| `secret.update` | `ok` (a refreshed store token, sealed to the owner, only for a ref handed with a live job), or `error` `refused` `kept_by_branch` for a single-keeper account a branch keeps and has pushed a sign-in for |
| `accounts.update {sealed, revision, keeps_own?}` | `accounts.updated {outcome, sealed?}`: `applied`, `stale` (not newer than the last one applied), `not_shared` (not an account this branch keeps there) or `reconcile` (a first push the library answers with its newer sign-in in `sealed`, sealed to the branch's box key, unless `keeps_own` is true); see [One refresh keeper](../server/branches.md#one-refresh-keeper) |
| `accounts.refresh_requests` | `accounts.refresh_wanted {accounts}`: up to 256 `{plugin_key, account_id}` this branch keeps there whose sign-in one of the library's own calls found expired, oldest first; or `error` `refused` for a node with no active owner. The branch refreshes each and pushes it as `accounts.update` |
| `scan.results` | `scan.accepted {batch, upserted}` |
| `scan.removed {account_id, batch, product_ids}` (at most 500 ids, after the job's rows) | `scan.accepted {batch, upserted}` (holdings removed), `lost`, or `error` `refused` |
| `scan.pass_end {account_id, sync_token, complete, full}` (one per account, last) | `scan.accepted {batch: 0, upserted}` (holdings a complete full pass pruned), `lost`, or `error` `refused` |
| `acquire.plan {after?}` | `acquire.targets {targets, destinations, next?}`: targets in holding-id order, only those after `after` (the last holding id the run was already planned), so titles that failed earlier in the run never fill the plan's 100-title cap. A plan looks at most 500 of the job's titles; when it stopped before looking at them all, `next` is the holding id to send as `after` next, even with no targets (titles another account already acquired add none). Each target is `{holding_id, plugin_key, account_id, title, call_number?, parent?, parent_call_number?}`, where `title` and `parent` are store listings `{product_id, source, marketplace, title, content_kind, is_abridged, asin?, isbn?, subtitle?, authors?, narrators?, series?, series_index?, series_product_id?, publisher?, categories?, length_minutes?, purchased_at?, published_at?}` (dates in RFC 3339) |
| `copy.offer {job_id, fence, holding_id, files}` (each file `{name, role, size, sha256, content_type?, probe?, track?, chapters?}`; `chapters`, on the primary audio only, is the store's chapter list for the whole copy, up to 2000 `{title, start_ms}` in order with at most 64 KiB of titles) | `upload.granted` (then the upload routes above; the commit answers `202 taking` until the library's acquire of the copy ends), or `error` (`refused` with `copy_too_large`, larger than the library's whole scratch quota, or `staging_full`, too little room in it now; `unsupported` from a library that predates offers) |
| `catalog.begin {share_books, include_branches}` | `catalog.session {fence, cursor, ancestry, destinations, wanted, members_books}`; `error` `refused` `reading_limit` while the branch's owner has a [reading limit](../server/branches.md#branches-of-patrons-with-a-reading-limit), or `refused` otherwise; `members_books` (absent reads as false) is the library's "Acquire all of this branch's members' books": the branch then also sends the members' books it lists (see [Acquiring all of a branch's members' books](../server/branches.md#acquiring-all-of-a-branchs-members-books)) |
| `catalog.sync {fence, batch, cursor, done, titles}` | `catalog.accepted {batch, upserted, skipped, wanted}`, or `lost`. Each `wanted` entry (here and in `catalog.session`) names a title as `{store, product_id, marketplace?}`: one product sold in two marketplaces is two titles, and `marketplace` is left out when the store has none. Each title file is `{key, size, content_type?, version?}`; `version` (at most 128 bytes) changes when the file's content does, so a file replaced in place changes the manifest digest. Frames are parsed strictly, so a library and branch must both understand `version` (it was added before the first release) |
| `catalog.offer {fence, store, product_id, marketplace?, digest, files}` (each file as in `copy.offer`; `digest` is the title's manifest digest as the branch read the files) | `upload.granted {upload_id, sealed_token, expires_in_secs}` (then the upload routes above, job id `catalog`; the commit answers `202 taking` until the library's acquire of the copy ends), `lost`, or `error` (`refused` with `edition_has_files`, `unknown_title`, `manifest_changed`, `copy_too_large` or `staging_full`; `unavailable` `no_destination`) |
| `catalog.questions` | `catalog.ask {works}`: up to 100 questions `{work, identifiers}` waiting for this branch (none while its owner has a reading limit), or `error` `refused` |
| `catalog.found {answers, missing}` | `ok`, or `error` `invalid` / `refused` (`reading_limit` as for `catalog.begin`; see [Shared catalog](../server/branches.md#shared-catalog)) |
| `requests.claim` | `requests.claimed {requests}`: up to 16 interlibrary requests `{job, generation, work, store, marketplace, product_id}` leased to this branch for 5 minutes, or `error` `refused` |
| `requests.finish {job, generation, outcome}` | `ok`, `lost` when the lease moved on, or `error` `invalid` for a malformed job id or generation; `outcome` is `accepted`, `not_listed` or `failed` (see [Requesting a book from a branch](../server/branches.md#requesting-a-book-from-a-branch)) |
| `window.books {after}` | `window.page {works, next?}`: up to 100 works `{work, identifiers, editions}` of the library's books, or `error` `refused` / `invalid` (see [Books in other libraries](../server/branches.md#books-in-other-libraries)). Each edition is `{edition, yours?, copy?}`; `copy` `{source_store?, content_type, bitrate_kbps?, lossless?, version}` describes the audio file the library holds of it (a lowercase `type/subtype` media type of at most 64 bytes, 1 to 20000 kbit/s, and a version of 1 to 64 letters, digits and `-` that changes when the file does) and is absent when it holds none. `after` and `next` are opaque cursor strings: empty or absent for the first page, otherwise up to 64 letters, digits and `-`. Each `next` sorts after the `after` it answers. |
| `copy.grant {store, marketplace?, product_id, languages?}` | `copy.granted {copy_id, sealed_token, expires_in_secs, copy, files}`: the copy the library holds of that listing's edition, for the node's owner. `copy` is the same object a `window.page` edition carries. `files` lists 1 to 1000 files `{name, role, size, content_type?, probe?, track?}` with distinct names, the primary audio (`role` `audio`) first and exactly once; the other roles are `part`, `chapter`, `pdf`, `cover`, `sidecar`, `transcript` and `epub`. `track` is the playing order: only the primary audio (always 1) and parts carry one, and a copy with parts numbers every one of them 1 to n. A file's place in the list is its `{n}` in the download route. The token is sealed to the node's box key and lives `expires_in_secs` (one hour). Otherwise `error` `refused` (not a branch this library trusts), `not_found` (the person may not take the edition, or the library holds no copy of it; one code for both), `invalid`, or `unavailable` (the library can't read its storage right now). |
| `person.push {records}` | `person.applied {applied, stale}`: up to 500 records of the node owner's own state (progress, bookmarks, title state, follows, exclusions), each stored when its version is newer than the one held; or `error` `refused` (not a branch this library trusts, or a node with no active owner) / `invalid` (a record past the limits; see [A person's state on every library](../server/branches.md#a-persons-state-on-every-library)) |
| `person.pull {after}` | `person.records {records, next, more}`: the node owner's records queued for this branch after the cursor `after`, which also confirms (deletes) the ones up to it; `more` when another page waits. Or `error` `refused` |
| `node.leaving` | `accepted`, then close 4403 (the node is revoked) |
| `scan.request {account, plugin_instance_id}` | `scan.planned {created, duplicates, queue_full}`, or `error` `forbidden` / `invalid` |
| `job.status {job_ids}` (at most 64) | `job.statuses {jobs}`: only jobs this node may claim |

A claim's `scope` is `own` (the default, left off the wire) or
`all_members`. Under `own` the owner hands a branch trusted with every job
(an Owner's or Administrator's) only the jobs whose accounts all belong to
the user who owns the node; `all_members` takes every job the node is
trusted with. A scope never widens trust. A branch always sends a
filter.

The owner also sends `wake` frames (deployment, install, placement,
configuration and revocation changes, `catalog.asked` when catalog
questions wait for a branch, `requests.queued` when interlibrary
requests do, and `person.changed` when records of the node owner's own
state wait for it), which the host acks. Secrets are
never frame text: job secrets, instance secrets, upload tokens and copy
tokens are sealed
to the node's box key and bound to the node and the job or instance they
belong to; a write-back is sealed to the owner's box key. A host job's
storefront guest that renews an account's tokens mid-job hands them back
([Refreshed credentials](../plugins/abi.md#refreshed-credentials)), and
the host writes them back to the owner this way, as the account row the
job was handed. A single-keeper account the branch keeps for that library
is the exception: the branch saves the refresh in its own library, and
its link pushes it up as `accounts.update`.

### The library key

A library often sits behind a reverse proxy or a tunnel that ends its TLS.
That server can read and rewrite what a branch and the library send, so
the two do not rely on TLS alone for the keys that protect secrets.

Every library has one Ed25519 identity key, made on first use and sealed in
`encrypted_secrets` (`kind = library_key`). Shared branches use the same
one. A branch keeps the public half with its link
(`library_links.library_key`) and accepts only answers the key signed:

| Signed answer | Covers |
| --- | --- |
| `enroll` and `enroll/oauth` | Library id, node id, both public keys the library recorded, the connection type, and the sealed `bootstrap` and `accounts` |
| `welcome` | Library id, node id, incarnation, the nonces of both sides, the library's origin, and `box_key` |

The branch learns the key when it joins:

- **With an invite**, from the invite itself. The invite's secret is never
  sent: it derives a second Ed25519 key, and the branch signs the library
  key, the link id, its own public keys and its version with it. The
  library stores only that key's public half, so nothing on the way can
  redeem the invite or put in keys of its own.
- **With a sign-in**, from the library's `info`, on first use. A server that
  rewrites every answer from that first request on could name a key of its
  own. **Settings → Branches** on the library and the page that joins both
  show the key, so a person can compare them. Such a server also carries
  the sign-in and the redeem request. If it swaps the branch's keys there,
  the signed answer gives it away and nothing joins, but what the answer
  held was sealed to the swapped key: the store accounts that person chose
  to bring, or a shared branch's database access. Only an invite rules that
  out.

A sign-in at a library this install joined before is refused with
`library_key_changed` when the key differs. An invite may replace it.

> [!NOTE]
> The signature covers the handshake, not each frame after it. A server
> that ends the TLS can still read frames and drop or change them. Store
> sign-ins, job secrets and upload tokens stay sealed to keys it does not
> have.

## The live socket (`/api/live`)

The web UI holds one WebSocket to `GET /api/live` (subprotocol
`bookclerk-live.v1`) and re-reads a panel's ordinary routes when the daemon
says its topic changed, instead of polling on timers. The socket carries
topic names and how far each has come only (`library`, `jobs`, `deliveries`, `nodes`, `config`,
`consents`, `libraries`, `users`, `discover`, `playback`, `notifications`,
`accounts`), never rows, ids or secrets:

```json
{"v":1,"type":"hello","topics":["jobs","nodes"],"marks":{"jobs":"41.5f0c9e1a.0","nodes":"7.5f0c9e1a.2"}}
{"v":1,"type":"changed","topics":["jobs"]}
```

`marks` says where each topic stands, as an opaque text that is another
one after every change. `GET /api/auth/me`, which the web UI waits for
before it shows a page, carries the same marks in its
`bookclerk-live-marks` header. All of the page's panels read after that
answer, so when the socket opens they read again only for topics whose mark
moved in between. Without marks (the header is left out when the library
takes more than a second to say where the topics stand), and when a lost
socket comes back, every panel reads again: a change in the gap is not
announced otherwise. When one of the page's first reads fails, the topics
the socket's opening left alone are read again once.

A panel reads again after a change at the pace the server answers
(`paced` in `ui/src/lib/live.ts`): one read at a time, then a rest of four
times as long as the read took, up to 10 seconds, and then one read for
everything that changed meanwhile. On a fast server the rest is too short to
notice.

- **Origin** must match exactly: the configured `integrations.public_origin`
  or, without one, `http://<Host>` for a loopback `Host` with no
  forwarding headers. Anything else (or no `Origin`) is `403
  origin_mismatch`, also with `auth.enabled = false`, so another site's
  page cannot open it.
- **Session.** The operator, or a signed-in user. The operator hears every
  topic; an Owner or Administrator hears `library`, `jobs`, `deliveries`,
  `nodes`, `users`, `discover`, `playback`, `notifications`,
  `accounts` and `theme`; anyone else hears `library`, `nodes`, `discover`,
  `playback`, `notifications`, `accounts` and `theme`. `discover` says only that someone's stored shelves
  changed, `playback` only that someone's progress or bookmarks did, and
  `notifications` only that someone's inbox did, `accounts` only that a
  store account was linked or revoked or a store sign-in ended; each page
  re-reads its own. `theme` says the library's look changed. The
  session is re-checked every 30 s, and a signed-out user's socket closes
  with 4401.
- Changes are found by reading revisions from the shared database every
  2 s (so a change made on any shared node, or by `bookclerk libraries
  join|leave`, is seen) and by in-process notices for immediate updates.
  Each topic has one counter row in `live_topic_revisions`, and every
  write to a topic's tables adds one to it in the same atomic batch as
  the write, so a poll is one statement over that small table rather
  than counting tables.
  A sweep that changes nothing (no expired claim, nothing to prune) leaves
  the counter alone. New code that writes one of these tables must bump
  its topic the same way (`exec_bumped`, or `bump` / `bump_if_stamped` /
  `bump_if_any` in a host batch or named plan).
  The first read is taken before `hello`, so nothing written after the
  client hears `hello` is missed. The client sends nothing; a binary frame
  closes the socket.
- While the socket is down, the UI polls as it used to and reconnects with
  backoff (1 s up to 30 s, jittered). Behind a reverse proxy, forward the
  WebSocket upgrade (see [Operations → Reverse proxy](../server/operations.md#reverse-proxy--tls)).
