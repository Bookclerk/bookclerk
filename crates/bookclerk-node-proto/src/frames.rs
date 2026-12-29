//! JSON frames `{v, id, type, ...}`.

use serde::{Deserialize, Serialize};

use crate::sealed::SecretRef;
use crate::{FRAME_VERSION, MAX_FRAME_BYTES};

/// A lease the host still holds when it reconnects (`hello.resume`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldFence {
    /// `job` or `delivery`.
    pub kind: String,
    /// Job id or delivery id.
    pub id: String,
    /// Lease generation the host holds.
    pub fence: i64,
}

/// What a frame says, tagged by `type`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Body {
    /// Host → owner: first frame.
    Hello {
        /// Node id the owner minted at enrollment.
        node_id: String,
        /// Host process incarnation (new on each start).
        incarnation: String,
        /// 32 random bytes, base64url without padding, new on each
        /// connection. The owner's [`Body::Welcome`] signs it, so an old
        /// welcome can't be played back.
        nonce: String,
        /// Host's Bookclerk version.
        #[serde(default)]
        software_version: String,
        /// Leases the host still holds from an earlier connection.
        #[serde(default)]
        resume: Vec<HeldFence>,
    },
    /// Owner → host: the nonce to sign.
    Challenge {
        /// 32 random bytes, base64url without padding.
        nonce: String,
        /// Library id (also signed).
        library_id: String,
    },
    /// Host → owner: proof of key possession.
    Auth {
        /// Ed25519 signature over [`crate::auth_transcript`], base64url
        /// without padding.
        sig: String,
    },
    /// Owner → host: the handshake succeeded.
    Welcome {
        /// Authenticated node id.
        node_id: String,
        /// Library id.
        library_id: String,
        /// The owner's X25519 box key for this connection, base64url
        /// without padding. The host seals token write-backs to it
        /// (`crate::seal_secret_update`), so no secret travels as frame
        /// text either way.
        box_key: String,
        /// The library's Ed25519 signature over the
        /// [`crate::WelcomeContext`], base64url without padding. The host
        /// checks it with the [`crate::LibraryKey`] it pinned when it
        /// joined, so nothing between the two can put in its own box key.
        sig: String,
    },
    /// Owner → host, right after [`Body::Welcome`] when the hello listed
    /// fences: which leases the owner renewed, which are lost, and which it
    /// could not check now. The host aborts lost work; every later frame
    /// under a lost fence is refused.
    Resumed {
        /// Leases renewed for this connection.
        #[serde(default)]
        renewed: Vec<HeldFence>,
        /// Leases that expired, were taken over, or are no longer trusted.
        #[serde(default)]
        lost: Vec<HeldFence>,
        /// Leases the owner could not check (a transient read or write
        /// failure). They are neither renewed nor lost: the host keeps the
        /// work and renews them as usual, and that `renew` decides.
        #[serde(default)]
        unchecked: Vec<HeldFence>,
        /// The lease, in seconds, the `renewed` fences now run for, counted
        /// from the host's `hello`. The owner's lease length may have
        /// changed while the host was away, so the host counts this rather
        /// than its original grant; absent when nothing was renewed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lease_secs: Option<u64>,
    },
    /// Either side: a request was not served. The connection stays open.
    Error {
        /// Stable code (`unsupported`, `invalid`, ...).
        code: String,
        /// Human-readable detail.
        #[serde(default)]
        message: String,
    },
    /// Host → owner: the host's own measurements, recorded in
    /// `node_status` like any node's heartbeat. Answered with
    /// [`Body::Accepted`].
    Heartbeat {
        /// RFC 3339 time the host daemon started.
        #[serde(default)]
        started_at: String,
        /// Promised heartbeat interval in seconds.
        interval_secs: u64,
        /// Detected CPU capacity in millicores.
        cpu_millicores: i64,
        /// Detected memory in bytes.
        #[serde(default)]
        memory_bytes: Option<i64>,
        /// Measured CPU in use, in millicores.
        #[serde(default)]
        cpu_used_millicores: Option<i64>,
        /// Measured memory available to new work.
        #[serde(default)]
        memory_available_bytes: Option<i64>,
        /// Free bytes on the host's files directory.
        #[serde(default)]
        files_dir_free_bytes: Option<i64>,
        /// The branch's `integrations.public_origin`, the address other
        /// installs reach it at; absent for a branch that has none (a
        /// local branch). The library keeps it only when
        /// [`crate::BranchOrigin::parse`] accepts it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        public_origin: Option<String>,
        /// The CPU, in millicores, of the branch's own budget it gives
        /// this library (its `node.runtime` budget cut to this library's
        /// share of the machine). The library records the smaller of this
        /// and its own budget for the node. Absent from a branch that
        /// reports none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget_cpu_millicores: Option<i64>,
        /// The memory, in bytes, of the branch's own budget it gives this
        /// library, like `budget_cpu_millicores`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget_memory_bytes: Option<i64>,
    },
    /// Host → owner: pull one work item. Answered with [`Body::Work`] or
    /// [`Body::NoWork`].
    Claim {
        /// [`ITEM_JOB`] (deliveries are not served yet).
        item: String,
        /// Job resource class; `network` when absent.
        #[serde(default)]
        class: Option<String>,
        /// The host's own narrowing: only jobs of these kinds whose every
        /// plugin its operator consented to, and whose work ([`ClaimScope`]).
        /// Absent claims everything the node is trusted with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<ClaimFilter>,
    },
    /// Owner → host: a claimed job, its lease, and its sealed secrets.
    Work {
        /// [`ITEM_JOB`].
        item: String,
        /// The job.
        job: WorkJob,
        /// Lease generation; every later frame for the job names it.
        fence: i64,
        /// Lease length; renew well within it.
        lease_secs: u64,
        /// The job's secrets sealed to the node's box key, bound to the
        /// node, job and fence (`crate::seal_secrets`). Absent when the job
        /// needs none.
        #[serde(default)]
        sealed_secrets: Option<String>,
        /// Plugin keys the job runs; the host runs it only when it still
        /// consents to every one.
        #[serde(default)]
        plugin_keys: Vec<String>,
        /// The one plugin of `plugin_keys` whose source guest runs the
        /// job (the others are destinations it writes); the owner hands a
        /// host only jobs that name one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_plugin_key: Option<String>,
        /// The claim resumed a suspended job: no attempt was spent, and the
        /// job's checkpoint applies.
        #[serde(default)]
        resumed: bool,
    },
    /// Owner → host: nothing to claim now.
    #[serde(rename = "none")]
    NoWork {
        /// Seconds to wait before claiming again.
        retry_after_secs: u64,
    },
    /// Host → owner: extend a lease. Answered with [`Body::Renewed`] or
    /// [`Body::Lost`].
    Renew {
        /// [`ITEM_JOB`].
        item: String,
        /// Job id.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// Progress text to record.
        #[serde(default)]
        progress: Option<String>,
    },
    /// Owner → host: the lease was extended.
    Renewed {
        /// Lease length from now.
        lease_secs: u64,
        /// The operator asked to cancel; stop and report `fail`.
        #[serde(default)]
        cancel: bool,
    },
    /// Owner → host: the fence no longer owns the item; abort it and drop
    /// its secrets.
    Lost {
        /// [`ITEM_JOB`].
        item: String,
        /// Job id.
        job_id: String,
        /// The fence that was refused.
        fence: i64,
    },
    /// Host → owner: the job finished. Answered with [`Body::Accepted`] or
    /// [`Body::Lost`].
    Complete {
        /// Job id.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// Outcome text recorded as the job's progress.
        #[serde(default)]
        detail: Option<String>,
    },
    /// Host → owner: the job failed. Answered with [`Body::Accepted`] or
    /// [`Body::Lost`].
    Fail {
        /// Job id.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// Stable error kind.
        error_kind: String,
        /// Operator-facing message (never a secret).
        #[serde(default)]
        message: String,
        /// For [`ACCOUNT_PERMISSION_NEEDED`]: the outside service the
        /// guest needed and the handed account it needed it for. The owner
        /// checks it before it asks anybody.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_permission: Option<AccountPermissionGrant>,
    },
    /// Host → owner: give a job back unrun (its operator no longer
    /// consents to the job's plugin, or its claim timed out before the
    /// `work` answer arrived). The job returns to pending without spending
    /// the attempt; whether the claim was a resume is the owner's own
    /// record, never the host's. Answered with [`Body::Accepted`] or
    /// [`Body::Lost`].
    Release {
        /// Job id.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// Stable reason (`awaiting_host_consent`, `claim_abandoned`, ...),
        /// for the log.
        #[serde(default)]
        reason: String,
    },
    /// Host → owner: one page of the deployments that target this host and
    /// should run. Answered with [`Body::Deployments`].
    #[serde(rename = "deployments.list")]
    DeploymentsList {
        /// The `next` of the previous page; absent for the first page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// Owner → host: one page of the answer to [`Body::DeploymentsList`],
    /// as many entries as fit a frame.
    Deployments {
        /// One entry per deployment, in deployment-id order, each after
        /// the request's `after`.
        items: Vec<RemoteDeployment>,
        /// Where the next page starts (the last entry's deployment id);
        /// absent on the last page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    /// Host → owner: `CONFIG` and `SECRETS` of an instance deployed to this
    /// host. Answered with [`Body::InstanceConfig`], or `error {code:
    /// "not_found"}` for an instance not deployed here.
    #[serde(rename = "instance.config")]
    InstanceConfigGet {
        /// Plugin instance id.
        instance_id: String,
    },
    /// Owner → host: the answer to [`Body::InstanceConfigGet`].
    InstanceConfig {
        /// Plugin instance id.
        instance_id: String,
        /// Instance document revision these values apply.
        revision: i64,
        /// `CONFIG`: schema defaults overlaid with the document.
        config: serde_json::Value,
        /// `SECRETS` as a JSON object, sealed to the node's box key and bound
        /// to the node, instance and revision
        /// (`crate::seal_instance_secrets`). Absent when the instance has
        /// none or they were withheld.
        #[serde(default)]
        sealed_secrets: Option<String>,
        /// True when the instance has secrets this node is not trusted
        /// with (it receives them only when its owner may see every job's
        /// secrets).
        #[serde(default)]
        secrets_withheld: bool,
    },
    /// Host → owner: the host's observation of one of its deployments
    /// (`materialized`, or `error` with a detail such as
    /// `awaiting_host_consent`). Answered with [`Body::Accepted`].
    Observation {
        /// Deployment id.
        deployment_id: String,
        /// `materialized` or `error`.
        status: String,
        /// Bounded detail.
        #[serde(default)]
        detail: String,
        /// Instance document revision the host applied.
        #[serde(default)]
        applied_config_revision: Option<i64>,
    },
    /// Host → owner: write back a refreshed store token. Accepted only for a
    /// secret handed out with the job under this still-live fence.
    #[serde(rename = "secret.update")]
    SecretUpdate {
        /// Job the secret was handed with.
        job_id: String,
        /// Lease generation it was handed under.
        fence: i64,
        /// The secret row.
        #[serde(rename = "ref")]
        secret_ref: SecretRef,
        /// The new value sealed to the connection's owner box key
        /// ([`Body::Welcome`]), bound to the node, job, fence and ref
        /// (`crate::seal_secret_update`).
        sealed_value: String,
    },
    /// Host → owner: one batch of a scan's book rows (decision 6). The
    /// owner checks the fence, the node's trust with the job, and every
    /// row's account before it writes any row to its library, on every
    /// batch. Answered with [`Body::ScanAccepted`], [`Body::Lost`], or
    /// `error {code: "refused"}`.
    #[serde(rename = "scan.results")]
    ScanResults {
        /// Job the rows belong to.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// Plugin key whose guest produced the rows (one of the job's).
        plugin_key: String,
        /// Batch number, from 1, for the logs.
        batch: u64,
        /// Book rows as the guest's `ScanBook` (camelCase JSON objects);
        /// at most [`MAX_SCAN_BATCH_ROWS`].
        books: Vec<serde_json::Value>,
    },
    /// Owner → host: a results batch was written, or a
    /// [`Body::ScanRemoved`] or [`Body::ScanPassEnd`] was applied.
    #[serde(rename = "scan.accepted")]
    ScanAccepted {
        /// The batch number (`0` for a pass end).
        batch: u64,
        /// Rows written, or for a removals batch or a pass end the holdings
        /// removed.
        upserted: u64,
    },
    /// Host → owner: product ids a delta pass reported gone from one
    /// account, sent after the job's rows and before that account's
    /// [`Body::ScanPassEnd`]. The owner checks the fence, the node's trust
    /// and the account as for a row naming it, then removes those
    /// holdings. Answered with [`Body::ScanAccepted`], [`Body::Lost`], or
    /// `error {code: "refused"}`.
    #[serde(rename = "scan.removed")]
    ScanRemoved {
        /// Job the pass belongs to.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// The job's source plugin key.
        plugin_key: String,
        /// The account the titles left.
        account_id: String,
        /// Batch number, from 1, for the logs.
        batch: u64,
        /// At most [`MAX_SCAN_REMOVED_IDS`] product ids.
        product_ids: Vec<String>,
    },
    /// Host → owner: how one account's pass ended, after all its rows and
    /// removals. The owner stores the sync token for the account's next
    /// pass and, after a complete full pass, removes the account's
    /// holdings this job's rows did not list. Answered with
    /// [`Body::ScanAccepted`], [`Body::Lost`], or `error {code: "refused"}`.
    #[serde(rename = "scan.pass_end")]
    ScanPassEnd {
        /// Job the pass belongs to.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// The job's source plugin key.
        plugin_key: String,
        /// The account the pass scanned.
        account_id: String,
        /// The plugin's token for the account's next pass, at most
        /// [`MAX_SCAN_SYNC_TOKEN_BYTES`]; empty when it keeps none.
        sync_token: String,
        /// The pass listed every title the account holds.
        complete: bool,
        /// The pass was full: it was sent no sync token, or restarted as a
        /// full pass after its token was refused.
        full: bool,
    },
    /// Host → owner: what an acquire job should fetch here. Answered with
    /// [`Body::AcquireTargets`], [`Body::Lost`], or `error`.
    #[serde(rename = "acquire.plan")]
    AcquirePlan {
        /// The acquire job.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// Only titles whose holding id sorts after this one: the last
        /// target this run already tried, so titles that failed earlier in
        /// the run never fill the plan's cap. Absent for the first plan.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// Owner → host: the titles to acquire and how to package them.
    #[serde(rename = "acquire.targets")]
    AcquireTargets {
        /// Titles still to acquire, each one of the job's accounts, in
        /// holding-id order and each after the plan's `after`.
        targets: Vec<AcquireTarget>,
        /// Every output destination deployed on the answering shared node,
        /// the primary first, each with its own packaging and naming
        /// options, so the host names each destination's files as a local
        /// acquire would.
        destinations: Vec<PlanDestination>,
        /// Present when the owner stopped before it looked at every title
        /// of the job (each plan looks at a bounded number, and titles
        /// that need no fetch add no target): ask again with this holding
        /// id as `after`, even when `targets` is empty. Absent, a plan
        /// with no new target means no title is left to try.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    /// Host → owner: offer one title's copy, which the library takes
    /// through its own acquire instead of the host naming its keys
    /// (`copy_offer_problem`). Answered with [`Body::UploadGranted`]: the
    /// files stream to the upload endpoint as an upload's do, the library
    /// keeps them aside until the commit, and the commit takes them into
    /// its destinations. Answered `error` with `refused` (with the reason)
    /// or `unavailable`, or [`Body::Lost`]. A library that predates offers
    /// answers `unsupported`, and the title fails on the host.
    #[serde(rename = "copy.offer")]
    CopyOffer {
        /// The acquire job.
        job_id: String,
        /// Lease generation the host holds.
        fence: i64,
        /// The account holding of the title the copy is for
        /// (`holdings.id` on the owner; one of the job's targets).
        holding_id: String,
        /// Every file of the copy, the primary audio first; a file's index
        /// here is its `<n>` on the upload endpoint.
        files: Vec<crate::copies::OfferedFile>,
    },
    /// Owner → host: the upload is open.
    #[serde(rename = "upload.granted")]
    UploadGranted {
        /// Upload id; the files go to `UPLOADS_PATH<upload_id>/files/<n>`.
        upload_id: String,
        /// The bearer token for the upload endpoint, sealed to the node's
        /// box key and bound to the node, job, fence and upload
        /// (`crate::seal_upload_token`).
        sealed_token: String,
        /// Seconds the token stays valid unless extended: the owner
        /// extends it while the job's fence is live (each renewal and each
        /// accepted file).
        expires_in_secs: u64,
    },
    /// Host → owner: queue a library scan on the library for the
    /// node's owner (H-5). The owner's scan planner runs as that user: an
    /// Owner or Administrator scanning every account gets one job per
    /// scan-enabled account, routed across the library's nodes and hosts;
    /// anyone else scans only the accounts they own. Answered with
    /// [`Body::ScanPlanned`] or `error {code: "forbidden" | "invalid" |
    /// "unavailable"}`.
    #[serde(rename = "scan.request")]
    ScanRequest {
        /// Scan only this store account (even when not scan-enabled).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        /// Pin every planned job to this plugin instance.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plugin_instance_id: Option<String>,
    },
    /// Owner → host: what a [`Body::ScanRequest`] queued.
    #[serde(rename = "scan.planned")]
    ScanPlanned {
        /// New jobs.
        created: Vec<String>,
        /// Jobs that were already pending or running.
        duplicates: Vec<String>,
        /// Planned jobs the queue had no room for.
        queue_full: u64,
    },
    /// Host → owner: the state of jobs this node may see (H-5). A job the
    /// node's owner could not have queued, or an unknown id, is left out.
    /// Answered with [`Body::JobStatuses`].
    #[serde(rename = "job.status")]
    JobStatus {
        /// Job ids, at most [`MAX_STATUS_JOBS`].
        job_ids: Vec<String>,
    },
    /// Owner → host: the jobs of a [`Body::JobStatus`].
    #[serde(rename = "job.statuses")]
    JobStatuses {
        /// One entry per visible job, in request order.
        jobs: Vec<JobStatusEntry>,
    },
    /// Owner → host: a message from the host's `node.<id>` queue. The host
    /// answers [`Body::Ack`] with the same frame id once it has acted.
    Wake {
        /// The queue message (`{"type": "deployment.changed", ...}`).
        message: serde_json::Value,
    },
    /// Host → owner: the wake with this frame id was handled.
    Ack {},
    /// Host → owner: this host is leaving the library (its operator chose
    /// Leave library). The owner revokes the node's credential and stops
    /// counting it as live at once, instead of waiting for missed
    /// heartbeats, answers [`Body::Accepted`], and closes the connection.
    #[serde(rename = "node.leaving")]
    NodeLeaving {},
    /// Branch → library: open (or reopen) this branch's catalog sync with
    /// the link's two settings. The library records them on the branch's
    /// node row and bumps its catalog fence, so frames under an older
    /// fence are lost. Answered with [`Body::CatalogSession`] or `error`.
    #[serde(rename = "catalog.begin")]
    CatalogBegin {
        /// "Share this branch's books with *library*".
        share_books: bool,
        /// "Include books from my own branches".
        include_branches: bool,
    },
    /// Library → branch: the answer to [`Body::CatalogBegin`].
    #[serde(rename = "catalog.session")]
    CatalogSession {
        /// The catalog fence every later `catalog.*` frame names.
        fence: i64,
        /// Resume after this cursor (empty: from the start).
        #[serde(default)]
        cursor: String,
        /// The library's ancestry: its own library id, then each library
        /// above it, up to the root.
        #[serde(default)]
        ancestry: Vec<String>,
        /// The library node's output destination ids, the primary first; a
        /// branch offers no title's copy while the list is empty, since the
        /// library has nowhere to take it.
        #[serde(default)]
        destinations: Vec<String>,
        /// Titles recorded earlier whose files have not arrived yet.
        #[serde(default)]
        wanted: Vec<crate::catalog::CatalogRef>,
        /// The library's "Acquire all of this branch's members' books":
        /// when true, the branch also sends the books its members acquired
        /// that it lists to this library, not only its owner's. Absent
        /// (older libraries) reads as false.
        #[serde(default)]
        members_books: bool,
    },
    /// Branch → library: one batch of shared titles (no account or user
    /// fields; see [`crate::CatalogTitle`]). Answered with
    /// [`Body::CatalogAccepted`], [`Body::Lost`] (`item = "catalog"`), or
    /// `error {code: "refused"}`.
    #[serde(rename = "catalog.sync")]
    CatalogSync {
        /// The catalog fence.
        fence: i64,
        /// Batch number, from 1, for the logs.
        batch: u64,
        /// The cursor after this batch's last title; the library resumes
        /// after it.
        cursor: String,
        /// True for the last batch of a pass. When the library's pass
        /// from an empty cursor is under way (a resumed pass included),
        /// titles it did not name are withdrawn; otherwise it changes
        /// nothing more.
        #[serde(default)]
        done: bool,
        /// The titles; at most [`crate::MAX_CATALOG_BATCH_TITLES`].
        titles: Vec<crate::catalog::CatalogTitle>,
    },
    /// Library → branch: a catalog batch was recorded.
    #[serde(rename = "catalog.accepted")]
    CatalogAccepted {
        /// The batch number.
        batch: u64,
        /// Titles recorded.
        upserted: u64,
        /// Titles not recorded because this library already holds them
        /// (no echo back).
        #[serde(default)]
        skipped: u64,
        /// Titles whose files the library wants.
        #[serde(default)]
        wanted: Vec<crate::catalog::CatalogRef>,
    },
    /// Branch → library: offer the copy of one recorded title the library
    /// wants, which the library takes through its own acquire as it takes
    /// a branch's acquire job copy ([`Body::CopyOffer`],
    /// `catalog_offer_problem`). Answered with [`Body::UploadGranted`] (the
    /// token sealed for job [`crate::CATALOG_ITEM`] under the catalog
    /// fence): the files stream to the upload endpoint, the library keeps
    /// them aside, and the commit takes them into its destinations under
    /// its own names. Answered `error` with `refused` (with the reason) or
    /// `unavailable`, or [`Body::Lost`].
    #[serde(rename = "catalog.offer")]
    CatalogOffer {
        /// The catalog fence.
        fence: i64,
        /// Store id of the title.
        store: String,
        /// Product id of the title.
        product_id: String,
        /// Marketplace of the title ([`crate::CatalogRef::marketplace`]);
        /// empty, and left out of the frame, when the store has none.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        marketplace: String,
        /// The manifest digest ([`crate::CatalogTitle::manifest_digest`])
        /// of the title as the branch read the offered files: the library
        /// refuses the offer (`manifest_changed`) unless it is the digest
        /// the title's holding shares, so files changed since the branch
        /// last listed the title are not recorded as that listing's.
        digest: String,
        /// Every file of the copy, the primary audio first; a file's index
        /// here is its `<n>` on the upload endpoint.
        files: Vec<crate::copies::OfferedFile>,
    },
    /// Branch → library: add the branch person's store connections to this
    /// library ("Add my connections to *library*"). `sealed` is an
    /// [`crate::AccountBundle`] sealed to the connection's owner box key
    /// ([`Body::Welcome`]) and bound to the library and node ids
    /// ([`crate::seal_account_offer`]). The library keeps them for the
    /// user its node row names as the branch's owner, under that user's
    /// account rule. Answered with [`Body::AccountsAdded`] or `error`.
    #[serde(rename = "accounts.add")]
    AccountsAdd {
        /// The sealed bundle, base64url without padding.
        sealed: String,
    },
    /// Library → branch: what became of an [`Body::AccountsAdd`].
    #[serde(rename = "accounts.added")]
    AccountsAdded {
        /// Accounts now connected here for the person.
        added: u64,
        /// Accounts the person had already connected here.
        #[serde(default)]
        already_here: u64,
        /// Accounts connected to someone else here; left as they are.
        #[serde(default)]
        taken: u64,
        /// Accounts that could not be kept.
        #[serde(default)]
        failed: u64,
        /// The library's operator does not let the person connect store
        /// accounts there; nothing was kept.
        #[serde(default)]
        not_allowed: bool,
    },
    /// Branch → library: the person disconnected this store account
    /// everywhere. The library unlinks it from the branch owner's
    /// identities when it came from this branch's person, and takes it
    /// back once no link holds it. Answered with [`Body::Accepted`] or
    /// `error`.
    #[serde(rename = "accounts.remove")]
    AccountsRemove {
        /// Provenance-qualified plugin key of the storefront.
        plugin_key: String,
        /// Store account id.
        account_id: String,
    },
    /// Branch → library: the newest sign-in of one single-keeper store
    /// account this branch keeps ("one refresh keeper" in the library
    /// catalog network ADR). `sealed` is an [`crate::AccountBundle`] of
    /// exactly that account, sealed and bound like [`Body::AccountsAdd`];
    /// `revision` is the keeper's revision of the sign-in (milliseconds
    /// since the Unix epoch of its newest secret write there, above 0).
    /// The library replaces its copy only when the account is its
    /// branch owner's, shared with this branch, and `revision` is above
    /// the last one it applied from it. Answered with
    /// [`Body::AccountsUpdated`] or `error`.
    #[serde(rename = "accounts.update")]
    AccountsUpdate {
        /// The sealed one-account bundle, base64url without padding.
        sealed: String,
        /// The keeper's revision of the sign-in.
        revision: i64,
        /// True when the branch was answered [`KeeperOutcome::Reconcile`]
        /// for this account and keeps its own sign-in, which is newer than
        /// the one the library sent it: the library then applies the push
        /// rather than answering with its own sign-in again. Left out when
        /// false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keeps_own: bool,
    },
    /// Library → branch: what became of an [`Body::AccountsUpdate`].
    #[serde(rename = "accounts.updated")]
    AccountsUpdated {
        /// What the library did with the sign-in.
        outcome: KeeperOutcome,
        /// With [`KeeperOutcome::Reconcile`] only: the library's own
        /// sign-in of the account, a one-account [`crate::AccountBundle`]
        /// sealed to the branch's box key
        /// ([`crate::seal_account_reconcile`]), base64url without padding.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sealed: Option<String>,
    },
    /// Branch → library: which of the single-keeper accounts this branch
    /// keeps for the library the library wants refreshed now (one of its
    /// own guest calls found the sign-in expired and was told not to
    /// refresh it there). Answered with [`Body::AccountsRefreshWanted`] or
    /// `error`.
    #[serde(rename = "accounts.refresh_requests")]
    AccountsRefreshRequests {},
    /// Library → branch: the accounts asked for by
    /// [`Body::AccountsRefreshRequests`], oldest request first, at most
    /// [`crate::MAX_REFRESH_WANTED`] (checked by
    /// [`crate::refresh_wanted_problem`]). The branch refreshes each one it
    /// keeps there and pushes the result (`accounts.update`), which clears
    /// the request.
    #[serde(rename = "accounts.refresh_wanted")]
    AccountsRefreshWanted {
        /// The accounts to refresh.
        accounts: Vec<crate::KeptAccountRef>,
    },
    /// Branch → library: send the catalog questions waiting for this
    /// branch (see [`crate::LookupWork`]). Answered with
    /// [`Body::CatalogAsk`], or `error {code: "refused"}` when the node is
    /// not a branch this library trusts.
    #[serde(rename = "catalog.questions")]
    CatalogQuestions {},
    /// Library → branch: the questions waiting for it, at most
    /// [`crate::MAX_LOOKUP_WORKS`]; empty when none is.
    #[serde(rename = "catalog.ask")]
    CatalogAsk {
        /// The questions.
        works: Vec<crate::lookup::LookupWork>,
    },
    /// Branch → library: answers to questions it was asked; a question
    /// with no answer means the branch cannot supply that work. Answered
    /// with [`Body::Accepted`] or `error`.
    #[serde(rename = "catalog.found")]
    CatalogFound {
        /// The answers, at most [`crate::MAX_LOOKUP_WORKS`].
        answers: Vec<crate::lookup::LookupAnswer>,
        /// Works of the batch the branch looked up and cannot supply, so
        /// the library stops asking until the answer expires.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        missing: Vec<String>,
    },
    /// Branch → library: claim the interlibrary requests waiting for this
    /// branch (see [`crate::BranchRequest`]). Answered with
    /// [`Body::RequestsClaimed`], or `error {code: "refused"}` when the
    /// node is not a branch this library trusts.
    #[serde(rename = "requests.claim")]
    RequestsClaim {},
    /// Library → branch: the requests now leased to it, at most
    /// [`crate::MAX_CLAIMED_REQUESTS`]; empty when none waits.
    #[serde(rename = "requests.claimed")]
    RequestsClaimed {
        /// The requests now leased to the asking branch, at most [`crate::MAX_CLAIMED_REQUESTS`].
        requests: Vec<crate::requests::BranchRequest>,
    },
    /// Branch → library: what it did with one claimed request. Answered
    /// with [`Body::Accepted`], [`Body::Lost`] (item
    /// [`crate::ITEM_REQUEST`]) when the lease is no longer the branch's,
    /// or `error`.
    #[serde(rename = "requests.finish")]
    RequestFinish {
        /// The request's job id.
        job: String,
        /// The lease generation it was claimed under.
        generation: i64,
        /// What the branch did.
        outcome: crate::requests::RequestOutcome,
    },
    /// Window → library: send the next page of the books this library
    /// holds for the window's person (the node's owner). Answered with
    /// [`Body::WindowPage`], or `error {code: "refused"}` when the node is
    /// not a branch this library trusts.
    #[serde(rename = "window.books")]
    WindowBooks {
        /// The `next` cursor of the previous page; empty (or absent) for
        /// the first page.
        #[serde(default)]
        after: crate::window::WindowCursor,
    },
    /// Library → window: one page of the person's books.
    #[serde(rename = "window.page")]
    WindowPage {
        /// The works, at most [`crate::MAX_WINDOW_WORKS`].
        works: Vec<crate::window::WindowWork>,
        /// The cursor to ask with for the next page; absent on the last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<crate::window::WindowCursor>,
    },
    /// Reader → library: ask for the copy this library holds of one
    /// edition, named by its store listing, for the node's owner
    /// (`copy_grant_problem`). Answered with [`Body::CopyGranted`], or `error`
    /// with `refused` (not a branch this library trusts), `not_found` (the
    /// person cannot take the edition, or the library holds no copy of it),
    /// `invalid`, or `unavailable` (the library cannot read its storage
    /// right now).
    #[serde(rename = "copy.grant")]
    CopyGrant {
        /// Store id of the edition's listing.
        store: String,
        /// The listing's marketplace; empty (or absent) for a store
        /// without marketplaces.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        marketplace: String,
        /// The listing's product id.
        product_id: String,
        /// The languages the reader keeps, best first
        /// ([`crate::copy_languages_problem`]): a library that wrote the
        /// copy once per language lists the first of them it holds
        /// instead of the language it plays. Empty (or absent) for the
        /// copy as the library plays it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        languages: Vec<String>,
    },
    /// Library → reader: the copy may be downloaded.
    #[serde(rename = "copy.granted")]
    CopyGranted {
        /// Copy id; the files are at `COPIES_PATH<copy_id>/files/<n>`.
        copy_id: String,
        /// The bearer token for the download endpoint, sealed to the
        /// node's box key and bound to the node and the copy
        /// (`crate::seal_copy_token`).
        sealed_token: String,
        /// Seconds the token stays valid.
        expires_in_secs: u64,
        /// What the copy is, as the library's page states it.
        copy: crate::window::WindowCopy,
        /// The copy's files; a file's index here is its `<n>`.
        files: Vec<crate::copies::CopyFile>,
    },
    /// Branch → library: records of the branch Owner's own state that
    /// changed since the library last took them (`crate::PersonRecord`),
    /// for the user who owns the node. Answered with
    /// [`Body::PersonApplied`], `error {code: "invalid"}` for a batch that
    /// breaks `crate::person_records_problem`, or `error {code:
    /// "refused"}` when the node is not a branch this library trusts.
    #[serde(rename = "person.push")]
    PersonPush {
        /// The records, at most [`crate::MAX_PERSON_RECORDS`].
        records: Vec<crate::person::PersonRecord>,
    },
    /// Library → branch: the pushed batch is stored.
    #[serde(rename = "person.applied")]
    PersonApplied {
        /// Records newer than what the library held, now applied.
        applied: u32,
        /// Records the library already held at that version or newer.
        stale: u32,
    },
    /// Branch → library: send the person's records the library has for
    /// this branch. Answered with [`Body::PersonRecords`] or `error`.
    #[serde(rename = "person.pull")]
    PersonPull {
        /// The `next` of the last [`Body::PersonRecords`] the branch
        /// stored; the library drops what it sent up to it. Zero for none.
        #[serde(default)]
        after: u64,
    },
    /// Library → branch: records of the person's state that changed on the
    /// library (or arrived there from another of the person's links) since
    /// the branch last took them.
    #[serde(rename = "person.records")]
    PersonRecords {
        /// The records, at most [`crate::MAX_PERSON_RECORDS`].
        records: Vec<crate::person::PersonRecord>,
        /// What to send as the next pull's `after` once these are stored.
        next: u64,
        /// True when more records wait after these.
        #[serde(default)]
        more: bool,
    },
    /// Branch → library: the branch's own Discover feed for the person the
    /// link is bound to (`crate::LinkedCard`, at most
    /// [`crate::MAX_LINKED_CARDS`]), and a request for the library's.
    /// Answered with [`Body::DiscoverCards`], `error {code: "invalid"}` for
    /// a list that breaks `crate::linked_cards_problem`, or `error {code:
    /// "refused"}` when the node is not a branch this library trusts.
    #[serde(rename = "discover.feed")]
    DiscoverFeed {
        /// The branch's cards, best first; empty when it has none to share.
        #[serde(default)]
        cards: Vec<crate::linked_feed::LinkedCard>,
    },
    /// Library → branch: the person's stored feed on the library, as it
    /// stands.
    #[serde(rename = "discover.cards")]
    DiscoverCards {
        /// The library's cards, best first.
        cards: Vec<crate::linked_feed::LinkedCard>,
        /// True when the feed was older than its inputs and the library
        /// queued its own refresh; asking again later gets the new one.
        #[serde(default)]
        refreshing: bool,
    },
    /// Owner → host: the request with this frame id was applied.
    #[serde(rename = "ok")]
    Accepted {},
    /// A frame type this side does not know.
    #[serde(other)]
    Unknown,
}

/// Most job ids one [`Body::JobStatus`] may ask about.
pub const MAX_STATUS_JOBS: usize = 64;

/// One job's state in [`Body::JobStatuses`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct JobStatusEntry {
    /// Job id.
    #[schema(example = "scan-7f3a9c1e")]
    pub id: String,
    /// Job kind (`scan`, `acquire`, ...).
    #[schema(example = "scan")]
    pub kind: String,
    /// `pending`, `running`, `succeeded`, `failed`, or `cancelled`.
    #[schema(example = "running")]
    pub state: String,
    /// Progress or result text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "12 of 40 titles")]
    pub progress: Option<String>,
    /// Structured error kind when it failed or was cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "handler")]
    pub error_kind: Option<String>,
    /// Error text when it failed or was cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "the store answered 503")]
    pub error_message: Option<String>,
}

/// Work item kind for jobs.
pub const ITEM_JOB: &str = "job";

/// What a host is willing to claim (`claim.filter`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimFilter {
    /// Job kinds the host runs.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// Plugin keys the host's operator consented to.
    #[serde(default)]
    pub plugins: Vec<String>,
    /// Whose work the host takes. Absent means [`ClaimScope::Own`].
    #[serde(default, skip_serializing_if = "ClaimScope::is_own")]
    pub scope: ClaimScope,
}

/// Whose work a host takes from a library (`claim.filter.scope`), as the
/// branch operator set it for that link.
///
/// The library still hands only work the node is trusted with: a scope
/// can narrow that trust, never widen it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimScope {
    /// Only work for the store accounts of the user who owns the node.
    #[default]
    Own,
    /// Work for any member of the library the node is trusted with
    /// ("Download for other members of *library*").
    AllMembers,
}

impl ClaimScope {
    /// True for [`ClaimScope::Own`], the default left off the wire.
    #[must_use]
    pub fn is_own(&self) -> bool {
        *self == Self::Own
    }
}

/// One deployment that targets a host (`deployments.items`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDeployment {
    /// Deployment id.
    pub deployment_id: String,
    /// Plugin instance the deployment runs.
    pub instance_id: String,
    /// The instance's plugin key.
    pub plugin_key: String,
    /// Desired state (`present`, `placed`).
    pub desired: String,
    /// Desired-row revision.
    pub revision: i64,
    /// True for the plugin's default instance (unpinned jobs use it).
    #[serde(default)]
    pub default_instance: bool,
    /// The plugin's active version; absent when none is installed.
    #[serde(default)]
    pub version: Option<RemoteVersion>,
}

/// The active version of a plugin a host is asked to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteVersion {
    /// Semver version.
    pub version: String,
    /// Manifest id (display alias).
    pub manifest_id: String,
    /// `plugin.toml` text.
    pub manifest_toml: String,
    /// Settings schema the version declares (JSON).
    pub settings: serde_json::Value,
    /// Per-target artifacts.
    pub artifacts: Vec<RemoteArtifact>,
    /// The grant the library's operator approved (JSON); empty while the
    /// version is unapproved, in which case nothing runs.
    #[serde(default)]
    pub grant_json: String,
    /// True when the publisher was verified at install.
    #[serde(default)]
    pub publisher_verified: bool,
}

/// One downloadable artifact of a [`RemoteVersion`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteArtifact {
    /// Bookclerk target (`linux-x64-gnu`, `any`, ...).
    pub target: String,
    /// `https:` URL, or `blob:sha256:<hex>` for an archive the owner stores
    /// (fetched from the owner's artifact endpoint, [`crate::ARTIFACTS_PATH`]).
    pub url: String,
    /// Archive format.
    pub format: String,
    /// Path inside the archive to the plugin root.
    pub archive_root: String,
    /// SHA-256 of the archive.
    pub archive_sha256: String,
    /// Payload-root digest of the extracted tree.
    pub payload_root_sha256: String,
    /// Executable inside the plugin root.
    pub executable: String,
}

/// A job handed to a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkJob {
    /// Job id.
    pub id: String,
    /// Job kind (`scan`, `acquire`, ...).
    pub kind: String,
    /// Kind-specific payload, as the owner stores it.
    pub payload: serde_json::Value,
    /// Claims of this job so far, this one included.
    pub attempt: i64,
    /// For a scan: which titles the owner's library imports. The owner
    /// writes every row a host returns, so the host scans with the
    /// owner's settings, never its own. Absent for other kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_import: Option<ScanImport>,
    /// True when every store account the job touches belongs to the user
    /// who owns the node: the branch's own books. A branch keeps its own
    /// copy of another member's book only when its operator asked for
    /// that. Absent means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_node_owner: bool,
    /// For a scan: the sync token the owner holds for each handed account
    /// whose last complete pass is recent enough to build on. The host's
    /// guest runs a delta pass from it; an account without one runs a full
    /// pass. At most [`MAX_SCAN_TOKENS`] entries. Absent means none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scan_tokens: Vec<ScanToken>,
    /// Store accounts among the handed credentials whose sign-in a branch
    /// other than this host keeps for the owner's library: the host's guest
    /// is told not to refresh them (`refreshKeptElsewhere`), and a guest
    /// that refuses an expired one fails the job with
    /// [`REFRESH_KEPT_ELSEWHERE`] so the owner asks that branch to refresh
    /// it. Absent means none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refresh_kept_elsewhere: Vec<String>,
    /// The outside services each handed account's owner allows, so the
    /// host's guest may use them. A guest that needs one that is not listed
    /// for the account sends nothing, and the job fails with
    /// [`ACCOUNT_PERMISSION_NEEDED`] so the owner's library asks them.
    /// Absent means none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub account_permissions: Vec<AccountPermissionGrant>,
    /// W3C `traceparent` of the code on the owner that queued the job, so
    /// the host's run of it joins the same trace. Absent when the job was
    /// queued outside any trace; the host starts a new trace for a missing
    /// or malformed value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_parent: Option<String>,
}

/// [`Body::Fail`] error kind of a handed job whose guest refused an expired
/// sign-in it was told not to refresh ([`WorkJob::refresh_kept_elsewhere`]).
pub const REFRESH_KEPT_ELSEWHERE: &str = "refresh_kept_elsewhere";

/// [`Body::Fail`] error kind of a handed job whose guest needed an outside
/// service the account's owner has not allowed
/// ([`WorkJob::account_permissions`]).
pub const ACCOUNT_PERMISSION_NEEDED: &str = "account_permission_needed";

/// [`Body::Fail`] error kind of a handed job whose store turned down the
/// account's saved sign-in, so the owner's library says that somebody has to
/// sign in again rather than only that the job failed.
pub const STORE_SIGN_IN_REFUSED: &str = "store_sign_in_refused";

/// One outside service, for one handed account: what its owner allows
/// ([`WorkJob::account_permissions`]), or what a guest needed
/// ([`Body::Fail`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPermissionGrant {
    /// The store account.
    pub account_id: String,
    /// Key of the plugin's `[[account_permissions]]` entry.
    pub permission: String,
    /// The service as the account's owner is shown it, never a URL.
    pub service: String,
}

/// The sync token an owner holds for one account a host scan covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanToken {
    /// The store account.
    pub account_id: String,
    /// The token, at most [`MAX_SCAN_SYNC_TOKEN_BYTES`].
    pub sync_token: String,
}

/// What a library did with a keeper's [`Body::AccountsUpdate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeeperOutcome {
    /// The library's copy now holds the pushed sign-in.
    Applied,
    /// The library already applied this revision or a newer one from the
    /// branch; nothing changed.
    Stale,
    /// The account is not the branch owner's here, or not shared with
    /// this branch; nothing changed. The keeper stops pushing it here.
    NotShared,
    /// The branch's first push of the account, and the library refreshed
    /// its own sign-in after it sent the account to the branch: nothing
    /// changed, and the answer carries the library's sign-in. The branch
    /// takes it when its own copy is still the one the library sent, and
    /// otherwise pushes its own again with `keeps_own`.
    Reconcile,
}

/// The owner's library import settings a host scan runs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanImport {
    /// Import podcast episodes.
    pub import_episodes: bool,
    /// Import subscription (Plus) titles.
    pub import_plus_titles: bool,
}

/// Most rows one [`Body::ScanResults`] batch may carry.
pub const MAX_SCAN_BATCH_ROWS: usize = 200;

/// Largest serialized row in a [`Body::ScanResults`] batch.
pub const MAX_SCAN_ROW_BYTES: usize = 32 * 1024;

/// Most product ids one [`Body::ScanRemoved`] batch may carry (a scan
/// page's own cap).
pub const MAX_SCAN_REMOVED_IDS: usize = 500;

/// Longest sync token a [`Body::ScanPassEnd`] or [`ScanToken`] may carry
/// (a scan page's own cap).
pub const MAX_SCAN_SYNC_TOKEN_BYTES: usize = 4096;

/// Most [`ScanToken`]s one [`WorkJob`] may carry.
pub const MAX_SCAN_TOKENS: usize = 256;

/// Longest product id a [`Body::ScanRemoved`] batch may carry.
pub const MAX_SCAN_PRODUCT_ID_BYTES: usize = 512;

/// Why a [`Body::ScanRemoved`] the owner received is malformed, or `None`
/// when it is one a host could send: a non-blank account id, at most
/// [`MAX_SCAN_REMOVED_IDS`] product ids, each non-blank, at most
/// [`MAX_SCAN_PRODUCT_ID_BYTES`] and free of control characters.
#[must_use]
pub fn scan_removed_problem(account_id: &str, product_ids: &[String]) -> Option<&'static str> {
    if account_id.trim().is_empty() {
        return Some("invalid_account");
    }
    if product_ids.len() > MAX_SCAN_REMOVED_IDS {
        return Some("batch_too_large");
    }
    let bad = |id: &String| {
        id.trim().is_empty()
            || id.len() > MAX_SCAN_PRODUCT_ID_BYTES
            || id.chars().any(char::is_control)
    };
    if product_ids.iter().any(bad) {
        return Some("invalid_product_id");
    }
    None
}

/// Why a [`Body::ScanPassEnd`] the owner received is malformed, or `None`
/// when it is one a host could send: a non-blank account id and a sync
/// token of at most [`MAX_SCAN_SYNC_TOKEN_BYTES`] with no control
/// characters.
#[must_use]
pub fn scan_pass_end_problem(account_id: &str, sync_token: &str) -> Option<&'static str> {
    if account_id.trim().is_empty() {
        return Some("invalid_account");
    }
    if sync_token.len() > MAX_SCAN_SYNC_TOKEN_BYTES || sync_token.chars().any(char::is_control) {
        return Some("invalid_token");
    }
    None
}

/// Most files one upload may declare.
pub const MAX_UPLOAD_FILES: usize = 512;

/// Largest file one upload may declare (8 GiB).
pub const MAX_UPLOAD_FILE_BYTES: u64 = 8 << 30;

/// Longest storage key an upload may declare.
pub const MAX_UPLOAD_KEY_BYTES: usize = 1024;

/// Longest destination id.
pub const MAX_DESTINATION_ID_BYTES: usize = 64;

/// One title an acquire job should fetch on a host
/// ([`Body::AcquireTargets`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcquireTarget {
    /// The owner's account holding of the title (`holdings.id`): the id the
    /// host's upload of it names.
    pub holding_id: String,
    /// Plugin key of the store that sells it.
    pub plugin_key: String,
    /// Store account that owns it.
    pub account_id: String,
    /// The title as the owner's library holds it, for naming and metadata.
    pub title: TargetTitle,
    /// The title's podcast parent as the owner's library holds it, when
    /// the title is an episode whose show an account of the same store
    /// holds there: a destination that saves episodes to the parent's
    /// folder names them from it, as an acquire on the owner would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TargetTitle>,
    /// The title's call number on the owner (the short id of its edition
    /// there), which the `<call number>` naming tag writes. A host acquires
    /// into a scratch library whose edition ids differ, so it names with
    /// this one to plan the same keys the owner grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_number: Option<CallNumber>,
    /// The podcast parent's call number on the owner, for a destination that
    /// saves episodes to the parent's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_call_number: Option<CallNumber>,
    /// The ids of the plan's destinations whose filter takes this title, in
    /// the plan's order: the title's target set, which the host writes and
    /// uploads to and nowhere else. An empty list means no destination
    /// takes it, so the host fails the title without fetching it. `None`
    /// comes from an owner that predates destination filters and means
    /// every destination of the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destinations: Option<Vec<String>>,
}

/// Why `target`'s destination list ([`AcquireTarget::destinations`]) does
/// not fit the plan it came with, or `None`: every id it names is one of
/// `plan`'s destinations, named once, in the plan's order.
///
/// # Arguments
///
/// * `target` - One target of an `acquire.targets` answer.
/// * `plan` - That answer's destinations, the primary first.
///
/// # Returns
///
/// `None` when the list fits (or is absent), otherwise a short reason.
#[must_use]
pub fn target_destinations_problem(
    target: &AcquireTarget,
    plan: &[PlanDestination],
) -> Option<&'static str> {
    let chosen = target.destinations.as_deref()?;
    if chosen.len() > plan.len() {
        return Some("too_many_destinations");
    }
    // Each id must match a plan destination after the previous match, so a
    // repeated or reordered id finds none.
    let mut rest = plan.iter();
    for id in chosen {
        if !rest.any(|destination| destination.id == *id) {
            return Some("unknown_destination");
        }
    }
    None
}

/// A title an [`AcquireTarget`] names, as the owner's library holds it:
/// the store listing's identity and the metadata a host names the title's
/// files from and seeds its scratch library with. The store and account
/// are the target's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetTitle {
    /// The store's product id of the listing (what the store fetches).
    pub product_id: String,
    /// The store's source name (`audible`, `librofm`, ...), as the
    /// listing's plugin reports it.
    pub source: String,
    /// The store marketplace the listing is sold in (`us`, `uk`, ...).
    pub marketplace: String,
    /// The edition's ASIN, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    /// The edition's ISBN, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
    /// The listing's title.
    pub title: String,
    /// The listing's subtitle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Authors, comma-separated, as the listing gives them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    /// Narrators, comma-separated, as the listing gives them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrators: Option<String>,
    /// The series name, when the title is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    /// The title's position in its series, as text (`1`, `2.5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_index: Option<String>,
    /// The store's product id of the series, or of an episode's show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_product_id: Option<String>,
    /// The publisher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Categories, comma-separated, as the listing gives them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<String>,
    /// Running time in whole minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_minutes: Option<i64>,
    /// Whether the listing is abridged.
    #[serde(default)]
    pub is_abridged: bool,
    /// `book`, `podcast` or `episode`.
    pub content_kind: String,
    /// When the account bought it, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchased_at: Option<String>,
    /// When it was published, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
}

/// Longest call number (see [`CallNumber`]).
pub const MAX_CALL_NUMBER_BYTES: usize = 16;

/// A title's short call number as the owner names it: 1 to
/// [`MAX_CALL_NUMBER_BYTES`] ASCII letters and digits, so it is safe in any
/// storage key segment. Deserializing anything else fails, which refuses
/// the whole frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CallNumber(String);

impl CallNumber {
    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CallNumber {
    type Error = &'static str;

    /// Accepts `value` when it is 1 to [`MAX_CALL_NUMBER_BYTES`] ASCII
    /// letters and digits.
    ///
    /// # Errors
    ///
    /// Returns an error naming the rule when `value` breaks it.
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty()
            || value.len() > MAX_CALL_NUMBER_BYTES
            || !value.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err("a call number is 1 to 16 ASCII letters and digits");
        }
        Ok(Self(value))
    }
}

impl From<CallNumber> for String {
    /// The id as text.
    fn from(id: CallNumber) -> Self {
        id.0
    }
}

/// One output destination of the shared node that answered an acquire plan
/// ([`Body::AcquireTargets`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDestination {
    /// Destination id on that shared node: its storage plugin's id, such
    /// as `local`, `s3` or `r2` (one destination per plugin).
    pub id: String,
    /// That destination's `DownloadOptions` (JSON): its naming templates,
    /// replacement characters and path limits.
    pub options: serde_json::Value,
}

/// True when `id` is a destination id: a short lowercase token.
#[must_use]
pub fn is_destination_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_DESTINATION_ID_BYTES
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

/// True when `key` is a relative storage key: no empty, `.` or `..`
/// segment, no backslash or control character, not absolute, at most
/// [`MAX_UPLOAD_KEY_BYTES`], and never a Windows path that leaves the
/// destination's root (`colon_is_safe`).
#[must_use]
pub fn is_storage_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_UPLOAD_KEY_BYTES
        && !key.starts_with('/')
        && !key.contains('\\')
        && !key.chars().any(char::is_control)
        && colon_is_safe(key)
        && key
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// True unless `key` starts with a Windows drive prefix (`C:x`, `C:`):
/// joined onto a local destination's root on Windows, that names a path on
/// another drive. It is the only form a relative key can take that leaves
/// the root there; a `:` anywhere else is an ordinary character of a title
/// (`Star Wars: X/...`) under the POSIX and S3 naming rules, which keep it.
/// A Windows local destination refuses `:` itself (NTFS alternate data
/// streams), whoever planned the key.
fn colon_is_safe(key: &str) -> bool {
    let mut bytes = key.bytes();
    !matches!(
        (bytes.next(), bytes.next()),
        (Some(drive), Some(b':')) if drive.is_ascii_alphabetic()
    )
}

/// What a node's probe found in an audio file it offers
/// ([`crate::OfferedFile::probe`]). The media type travels as
/// [`crate::OfferedFile::content_type`].
///
/// The library stores these values as the sender states them: the sender
/// is a node it trusts with the title, and they decide only which of two
/// copies of one edition is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadProbe {
    /// Average audio bitrate in kilobits per second, 1 to
    /// [`MAX_PROBE_BITRATE_KBPS`]; absent when the file states no running
    /// time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// True for a lossless encoding (FLAC, ALAC).
    #[serde(default)]
    pub lossless: bool,
    /// Plain id of the storefront the copy was downloaded from
    /// ([`crate::is_store_id`]), when the sender knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_store: Option<String>,
    /// The file's audio streams, in the order the container lists them, at
    /// most [`MAX_PROBE_STREAMS`]; empty when the sender recorded none (a
    /// probe from before streams were recorded, or an older sender).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<ProbeStream>,
}

/// Most streams an [`UploadProbe`] may list: the tag reader's own limit.
pub const MAX_PROBE_STREAMS: usize = 32;

/// Longest [`ProbeStream::language`], in bytes: a BCP 47 tag of the
/// length the tag reader keeps.
pub const MAX_PROBE_LANGUAGE_BYTES: usize = 35;

/// Longest [`ProbeStream::role`] or [`ProbeStream::codec`] name, in bytes.
pub const MAX_PROBE_NAME_BYTES: usize = 16;

/// Longest running time a [`ProbeStream`] may state, in milliseconds
/// (1,000 hours): above any audiobook.
pub const MAX_PROBE_DURATION_MS: u64 = 1_000 * 60 * 60 * 1_000;

/// One audio stream of a probed file, as the sender's probe recorded it
/// ([`UploadProbe::streams`]).
///
/// Like the rest of the probe it is the sender's word, used only to choose
/// between copies; the receiver probes what it stores. Names the receiver
/// does not know (a role or codec added later) are kept as stated and read
/// as unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeStream {
    /// The container's own id for the stream (an MP4 track id, an Ogg
    /// serial number, a Matroska track number; 0 for a container with one
    /// stream); distinct within the file.
    pub track: u32,
    /// The stream's language as a code of ASCII letters, digits and `-`
    /// (`en`, `es-MX`), at most [`MAX_PROBE_LANGUAGE_BYTES`]; absent when
    /// the file says none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// What the stream is to a listener: `main`, `dub`, `commentary`,
    /// `description` or `other` (a lowercase name of at most
    /// [`MAX_PROBE_NAME_BYTES`]).
    pub role: String,
    /// True for the one stream a player without a track picker plays.
    #[serde(default)]
    pub default: bool,
    /// The audio encoding (`aac`, `opus`, ...), a lowercase name of at most
    /// [`MAX_PROBE_NAME_BYTES`]; absent when the probe named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    /// The stream's own average bitrate in kilobits per second, 1 to
    /// [`MAX_PROBE_BITRATE_KBPS`]; absent when the file states none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// The stream's running time in milliseconds, 1 to
    /// [`MAX_PROBE_DURATION_MS`]; absent when the file states none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// True for a role or codec name: 1 to [`MAX_PROBE_NAME_BYTES`] lowercase
/// ASCII letters and digits, with `_` after the first.
fn is_probe_name(name: &str) -> bool {
    name.len() <= MAX_PROBE_NAME_BYTES
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// True for a stream language: 1 to [`MAX_PROBE_LANGUAGE_BYTES`] ASCII
/// letters, digits and `-`, starting with a letter.
#[must_use]
pub fn is_probe_language(language: &str) -> bool {
    language.len() <= MAX_PROBE_LANGUAGE_BYTES
        && language
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic())
        && language
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl ProbeStream {
    /// True when every field is within its documented shape.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        self.language.as_deref().is_none_or(is_probe_language)
            && is_probe_name(&self.role)
            && self.codec.as_deref().is_none_or(is_probe_name)
            && self
                .bitrate_kbps
                .is_none_or(|kbps| (1..=MAX_PROBE_BITRATE_KBPS).contains(&kbps))
            && self
                .duration_ms
                .is_none_or(|ms| (1..=MAX_PROBE_DURATION_MS).contains(&ms))
    }
}

/// Highest bitrate an [`UploadProbe`] may state, in kilobits per second:
/// above any audiobook encoding, so a forged value cannot win by size alone.
pub const MAX_PROBE_BITRATE_KBPS: u32 = 20_000;

impl UploadProbe {
    /// True when the bitrate, if stated, is 1 to
    /// [`MAX_PROBE_BITRATE_KBPS`], the storefront, if named, is a store
    /// id ([`crate::is_store_id`]), and the streams are at most
    /// [`MAX_PROBE_STREAMS`] well-formed ones with distinct tracks and at
    /// most one default.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        let mut tracks: Vec<u32> = self.streams.iter().map(|s| s.track).collect();
        tracks.sort_unstable();
        tracks.dedup();
        self.bitrate_kbps
            .is_none_or(|kbps| (1..=MAX_PROBE_BITRATE_KBPS).contains(&kbps))
            && self
                .source_store
                .as_deref()
                .is_none_or(crate::catalog::is_store_id)
            && self.streams.len() <= MAX_PROBE_STREAMS
            && tracks.len() == self.streams.len()
            && self.streams.iter().filter(|s| s.default).count() <= 1
            && self.streams.iter().all(ProbeStream::is_well_formed)
    }

    /// The stream a reader in `language` hears: the first main stream
    /// whose language has the same primary subtag (case ignored), else
    /// the first stream in it of any role; `None` when no stream is in
    /// that language.
    ///
    /// # Arguments
    ///
    /// * `language` - A code such as `es` or `es-MX`; only its primary
    ///   subtag is compared.
    #[must_use]
    pub fn stream_in(&self, language: &str) -> Option<&ProbeStream> {
        let primary = |code: &str| code.split('-').next().unwrap_or(code).to_ascii_lowercase();
        let wanted = primary(language);
        let mut in_language = self
            .streams
            .iter()
            .filter(|s| s.language.as_deref().is_some_and(|l| primary(l) == wanted));
        let first = in_language.clone().next();
        in_language.find(|s| s.role == "main").or(first)
    }
}

/// Body of `POST <UPLOADS_PATH><upload_id>/commit`: an empty object. A
/// commit never completes a job (a branch reports that with `complete`),
/// so a body asking to finish one is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadCommitRequest {}

/// Answer of the upload endpoint (every status carries one).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UploadAnswer {
    /// Stable outcome: `received`, `partial` (a part that is not the
    /// file's last was taken), `committed`, `taking` (an offered copy's
    /// commit is still running on the library: commit again to wait for
    /// it), `lost`, `refused`, `misdirected`, `unauthorized`,
    /// `unavailable`.
    #[schema(example = "received")]
    pub status: String,
    /// Why, for `refused`, and `resume` for an `unavailable` part that
    /// does not continue the open file at [`Self::offset`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "size_mismatch")]
    pub reason: Option<String>,
    /// For `partial`, and an `unavailable` part with reason `resume`: the
    /// offset of the next byte of the file the owner needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 67_108_864)]
    pub offset: Option<u64>,
}

/// One frame: the envelope and its body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    /// Envelope version; always [`FRAME_VERSION`].
    pub v: u32,
    /// Request id, echoed by the answer.
    pub id: String,
    /// The body, tagged by `type`.
    #[serde(flatten)]
    pub body: Body,
}

/// Why a frame was not accepted.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FrameError {
    /// More than [`MAX_FRAME_BYTES`].
    #[error("frame exceeds {MAX_FRAME_BYTES} bytes")]
    TooLarge,
    /// Not a JSON frame of the expected shape.
    #[error("malformed frame")]
    Malformed,
    /// `v` is not [`FRAME_VERSION`].
    #[error("unsupported frame version {0}")]
    Version(u32),
}

impl Frame {
    /// A version-1 frame.
    #[must_use]
    pub fn new(id: impl Into<String>, body: Body) -> Self {
        Self {
            v: FRAME_VERSION,
            id: id.into(),
            body,
        }
    }

    /// Parses a text frame, checking size and version.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError`] for an oversized, malformed, or wrong-version
    /// frame.
    pub fn parse(text: &str) -> Result<Self, FrameError> {
        if text.len() > MAX_FRAME_BYTES {
            return Err(FrameError::TooLarge);
        }
        let frame: Self = serde_json::from_str(text).map_err(|_| FrameError::Malformed)?;
        if frame.v != FRAME_VERSION {
            return Err(FrameError::Version(frame.v));
        }
        Ok(frame)
    }

    /// Serializes the frame as JSON text.
    #[must_use]
    pub fn to_text(&self) -> String {
        // A frame is plain strings and numbers; serializing cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Why a branch would refuse one `deployments` page answering
/// `deployments.list {after}`, or `None` when it takes it: every entry's
/// deployment id sorts byte-wise after `after` and after the entry before
/// it (so no deployment is listed twice), and `next`, when present, sorts
/// after `after` and is not before the last entry. A page that breaks this
/// would let a library keep a branch paging forever or list a deployment
/// twice, so the branch drops the whole listing and retries.
///
/// # Arguments
///
/// * `after` - The cursor the branch asked with (`None` for the first
///   page).
/// * `items` - The page's entries.
/// * `next` - The page's next cursor.
#[must_use]
pub fn deployments_page_problem(
    after: Option<&str>,
    items: &[RemoteDeployment],
    next: Option<&str>,
) -> Option<&'static str> {
    let mut previous = after;
    for item in items {
        if previous.is_some_and(|previous| item.deployment_id.as_str() <= previous) {
            return Some("unordered_deployments");
        }
        previous = Some(item.deployment_id.as_str());
    }
    if let Some(next) = next {
        if previous.is_some_and(|previous| next < previous)
            || after.is_some_and(|after| next <= after)
        {
            return Some("invalid_cursor");
        }
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A claim scope is left off the wire when it is the default, parses
    /// back to the default when absent, and an unknown scope is refused.
    /// `upload.grant` is gone: a branch offers each title's copy and ends
    /// its job with `complete`, so the frame reads as an unknown one (which
    /// the library answers with an error), and a commit body that still
    /// asks to finish the job is refused.
    #[test]
    fn an_upload_grant_and_a_finishing_commit_are_refused() {
        let grant = r#"{"v":1,"id":"u1","type":"upload.grant","job_id":"j1","fence":2,"holding_id":"h1","primary_key":"A/T/T.m4b","files":[]}"#;
        assert_eq!(Frame::parse(grant).unwrap().body, Body::Unknown);
        // A catalog upload naming storage keys is gone too: a branch
        // offers its catalog copies (`catalog.offer`).
        let upload = r#"{"v":1,"id":"u2","type":"catalog.upload","fence":2,"store":"audible","product_id":"B1","files":[]}"#;
        assert_eq!(Frame::parse(upload).unwrap().body, Body::Unknown);
        assert!(serde_json::from_str::<UploadCommitRequest>("{}").is_ok());
        assert!(serde_json::from_str::<UploadCommitRequest>(r#"{"finish":true}"#).is_err());
    }

    #[test]
    fn a_claim_scope_defaults_to_own_and_refuses_unknown_text() {
        let own = ClaimFilter {
            kinds: vec!["scan".into()],
            plugins: vec!["store".into()],
            scope: ClaimScope::Own,
        };
        let text = serde_json::to_string(&own).unwrap();
        assert!(!text.contains("scope"), "{text}");
        let parsed: ClaimFilter = serde_json::from_str(r#"{"kinds":["scan"]}"#).unwrap();
        assert_eq!(parsed.scope, ClaimScope::Own);
        let all: ClaimFilter = serde_json::from_str(r#"{"scope":"all_members"}"#).unwrap();
        assert_eq!(all.scope, ClaimScope::AllMembers);
        assert!(serde_json::from_str::<ClaimFilter>(r#"{"scope":"everyone"}"#).is_err());
    }

    /// A target's destination list fits its plan only when each id is one
    /// of the plan's destinations, named once, in the plan's order; no list
    /// always fits.
    #[test]
    fn a_target_names_only_its_plans_destinations_in_order() {
        let plan: Vec<PlanDestination> = ["local", "nas", "s3"]
            .into_iter()
            .map(|id| PlanDestination {
                id: id.into(),
                options: serde_json::json!({}),
            })
            .collect();
        let target = |destinations: Option<&[&str]>| -> AcquireTarget {
            let mut value = serde_json::json!({
                "holding_id": "b",
                "plugin_key": "store",
                "account_id": "a",
                "title": {"product_id": "p", "source": "store", "marketplace": "us", "title": "T", "content_kind": "book"},
            });
            if let Some(ids) = destinations {
                value["destinations"] = serde_json::json!(ids);
            }
            serde_json::from_value(value).unwrap()
        };
        for fits in [
            None,
            Some(&[][..]),
            Some(&["local"][..]),
            Some(&["nas", "s3"][..]),
            Some(&["local", "nas", "s3"][..]),
        ] {
            assert_eq!(
                target_destinations_problem(&target(fits), &plan),
                None,
                "{fits:?}"
            );
        }
        for (bad, why) in [
            (&["r2"][..], "unknown_destination"),
            (&["s3", "local"][..], "unknown_destination"),
            (&["nas", "nas"][..], "unknown_destination"),
            (&["local", "nas", "s3", "s3"][..], "too_many_destinations"),
        ] {
            assert_eq!(
                target_destinations_problem(&target(Some(bad)), &plan),
                Some(why),
                "{bad:?}"
            );
        }
        let absent = serde_json::to_value(target(None)).unwrap();
        assert!(absent.get("destinations").is_none(), "{absent}");
    }

    #[test]
    fn a_call_number_is_short_ascii_alphanumeric_or_the_frame_is_refused() {
        let target = |id: &str| {
            serde_json::json!({
                "holding_id": "b",
                "plugin_key": "store",
                "account_id": "a",
                "title": {"product_id": "p", "source": "store", "marketplace": "us", "title": "T", "content_kind": "book"},
                "call_number": id,
            })
        };
        let ok: AcquireTarget = serde_json::from_value(target("Ab12cd34")).unwrap();
        assert_eq!(
            ok.call_number.as_ref().map(CallNumber::as_str),
            Some("Ab12cd34")
        );
        assert_eq!(
            serde_json::to_value(&ok).unwrap()["call_number"],
            serde_json::json!("Ab12cd34")
        );
        for bad in [
            "",
            "a/b",
            "..",
            "a b",
            "ab-cd",
            "x".repeat(17).as_str(),
            "é",
        ] {
            assert!(
                serde_json::from_value::<AcquireTarget>(target(bad)).is_err(),
                "{bad:?}"
            );
        }
        let absent: AcquireTarget = serde_json::from_value(serde_json::json!({
            "holding_id": "b", "plugin_key": "store", "account_id": "a",
            "title": {"product_id": "p", "source": "store", "marketplace": "us", "title": "T", "content_kind": "book"},
        }))
        .unwrap();
        assert_eq!(absent.call_number, None);
        assert!(!serde_json::to_string(&absent)
            .unwrap()
            .contains("call_number"));
    }

    #[test]
    fn storage_keys_are_relative_and_probes_bounded() {
        assert!(is_storage_key("Author/Title/Title.m4b"));
        for bad in ["", "/abs.m4b", "a/../b.m4b", "a//b", "./a", "a\\b", "a\nb"] {
            assert!(!is_storage_key(bad), "{bad:?}");
        }
        // A drive prefix would leave a Windows root.
        for bad in ["C:x", "C:", "c:x/a.m4b", "Z:/a.m4b"] {
            assert!(!is_storage_key(bad), "{bad:?}");
        }
        // Any other colon is part of a title name.
        for good in [
            "Star Wars: X/Book.m4b",
            "Author/Book: Subtitle/Book.m4b",
            "AB:c/d.m4b",
            "1:x.m4b",
        ] {
            assert!(is_storage_key(good), "{good:?}");
        }
        assert!(!is_storage_key(&"k".repeat(MAX_UPLOAD_KEY_BYTES + 1)));
        // A probe travels only what it states, and is bounded.
        let good = UploadProbe {
            bitrate_kbps: Some(125),
            lossless: false,
            source_store: Some("audible".into()),
            streams: Vec::new(),
        };
        assert!(good.is_well_formed());
        assert!(UploadProbe {
            bitrate_kbps: None,
            lossless: true,
            source_store: None,
            streams: Vec::new(),
        }
        .is_well_formed());
        for bitrate_kbps in [0, MAX_PROBE_BITRATE_KBPS + 1] {
            assert!(!UploadProbe {
                bitrate_kbps: Some(bitrate_kbps),
                ..good.clone()
            }
            .is_well_formed());
        }
        for store in ["", "Audible", "a b", &"s".repeat(65)] {
            assert!(!UploadProbe {
                source_store: Some(store.into()),
                ..good.clone()
            }
            .is_well_formed());
        }
        let text = serde_json::to_string(&good).unwrap();
        assert_eq!(
            text,
            r#"{"bitrate_kbps":125,"lossless":false,"source_store":"audible"}"#
        );
        assert_eq!(serde_json::from_str::<UploadProbe>(&text).unwrap(), good);
        assert!(
            serde_json::from_str::<UploadProbe>(r#"{"lossless":false,"codec":"aac"}"#).is_err()
        );
    }

    #[test]
    fn probe_streams_are_bounded_and_found_by_language() {
        let stream = |track: u32, language: &str, role: &str| ProbeStream {
            track,
            language: Some(language.into()),
            role: role.into(),
            default: false,
            codec: Some("aac".into()),
            bitrate_kbps: Some(64),
            duration_ms: Some(36_000_000),
        };
        let mut probe = UploadProbe {
            bitrate_kbps: Some(128),
            lossless: false,
            source_store: None,
            streams: vec![
                ProbeStream {
                    default: true,
                    ..stream(1, "en", "main")
                },
                stream(2, "es-MX", "commentary"),
                stream(3, "es", "main"),
            ],
        };
        assert!(probe.is_well_formed());
        assert_eq!(probe.stream_in("es").map(|s| s.track), Some(3));
        assert_eq!(probe.stream_in("ES-ES").map(|s| s.track), Some(3));
        assert_eq!(probe.stream_in("de"), None);
        let text = serde_json::to_string(&probe).unwrap();
        assert_eq!(serde_json::from_str::<UploadProbe>(&text).unwrap(), probe);
        // A newer sender's role or codec reads as stated.
        probe.streams[1].role = "sign_language".into();
        probe.streams[1].codec = Some("lc3".into());
        assert!(probe.is_well_formed());
        let broken: [fn(&mut UploadProbe); 9] = [
            |p| p.streams[1].track = 1,
            |p| p.streams[1].default = true,
            |p| p.streams[0].language = Some("-en".into()),
            |p| p.streams[0].language = Some("x".repeat(MAX_PROBE_LANGUAGE_BYTES + 1)),
            |p| p.streams[0].role = "Main".into(),
            |p| p.streams[0].codec = Some(String::new()),
            |p| p.streams[0].bitrate_kbps = Some(0),
            |p| p.streams[0].duration_ms = Some(MAX_PROBE_DURATION_MS + 1),
            |p| {
                p.streams = (0..=u32::try_from(MAX_PROBE_STREAMS).unwrap())
                    .map(|track| ProbeStream {
                        track,
                        ..p.streams[2].clone()
                    })
                    .collect();
            },
        ];
        for (at, breaks) in broken.iter().enumerate() {
            let mut bad = probe.clone();
            breaks(&mut bad);
            assert!(!bad.is_well_formed(), "case {at}");
        }
    }

    #[test]
    fn scan_requests_and_job_status_round_trip() {
        let all = Frame::new(
            "9",
            Body::ScanRequest {
                account: None,
                plugin_instance_id: None,
            },
        );
        let text = all.to_text();
        assert!(text.contains(r#""type":"scan.request""#), "{text}");
        assert!(!text.contains("account"), "{text}");
        assert_eq!(Frame::parse(&text).unwrap(), all);
        let one = Frame::parse(r#"{"v":1,"id":"9","type":"scan.request","account":"a1"}"#).unwrap();
        assert_eq!(
            one.body,
            Body::ScanRequest {
                account: Some("a1".into()),
                plugin_instance_id: None,
            }
        );
        let planned = Frame::new(
            "9",
            Body::ScanPlanned {
                created: vec!["scan-1".into()],
                duplicates: vec!["scan-2".into()],
                queue_full: 1,
            },
        );
        assert_eq!(Frame::parse(&planned.to_text()).unwrap(), planned);
        let status = Frame::new(
            "10",
            Body::JobStatus {
                job_ids: vec!["scan-1".into()],
            },
        );
        assert!(status.to_text().contains(r#""type":"job.status""#));
        assert_eq!(Frame::parse(&status.to_text()).unwrap(), status);
        let statuses = Frame::new(
            "10",
            Body::JobStatuses {
                jobs: vec![JobStatusEntry {
                    id: "scan-1".into(),
                    kind: "scan".into(),
                    state: "failed".into(),
                    progress: None,
                    error_kind: Some("handler".into()),
                    error_message: Some("boom".into()),
                }],
            },
        );
        assert_eq!(Frame::parse(&statuses.to_text()).unwrap(), statuses);
    }

    #[test]
    fn frames_round_trip_and_unknown_types_parse() {
        let hello = Frame::new(
            "1",
            Body::Hello {
                node_id: "n".into(),
                incarnation: "i".into(),
                nonce: "bm9uY2U".into(),
                software_version: "1.0.0".into(),
                resume: vec![HeldFence {
                    kind: "job".into(),
                    id: "7".into(),
                    fence: 3,
                }],
            },
        );
        let text = hello.to_text();
        assert!(text.contains(r#""type":"hello""#), "{text}");
        assert_eq!(Frame::parse(&text).unwrap(), hello);

        let unknown = Frame::parse(r#"{"v":1,"id":"2","type":"kv.get","key":"k"}"#).unwrap();
        assert_eq!(unknown.body, Body::Unknown);
        let claim = Frame::parse(r#"{"v":1,"id":"2","type":"claim","item":"job"}"#).unwrap();
        assert_eq!(
            claim.body,
            Body::Claim {
                item: ITEM_JOB.into(),
                class: None,
                filter: None,
            }
        );
        let job_id = || "scan-1".to_string();
        for (body, tag) in [
            (
                Body::NoWork {
                    retry_after_secs: 5,
                },
                "none",
            ),
            (Body::Accepted {}, "ok"),
            (Body::Ack {}, "ack"),
            (Body::NodeLeaving {}, "node.leaving"),
            (
                Body::Renew {
                    item: ITEM_JOB.into(),
                    job_id: job_id(),
                    fence: 2,
                    progress: None,
                },
                "renew",
            ),
            (
                Body::Lost {
                    item: ITEM_JOB.into(),
                    job_id: job_id(),
                    fence: 2,
                },
                "lost",
            ),
            (
                Body::Complete {
                    job_id: job_id(),
                    fence: 2,
                    detail: Some("d".into()),
                },
                "complete",
            ),
            (
                Body::Fail {
                    job_id: job_id(),
                    fence: 2,
                    error_kind: "k".into(),
                    message: "m".into(),
                    account_permission: Some(AccountPermissionGrant {
                        account_id: "a".into(),
                        permission: "device".into(),
                        service: "one.example".into(),
                    }),
                },
                "fail",
            ),
            (
                Body::Work {
                    item: ITEM_JOB.into(),
                    job: WorkJob {
                        id: job_id(),
                        kind: "scan".into(),
                        payload: serde_json::json!({"account": "a"}),
                        attempt: 1,
                        scan_import: Some(ScanImport {
                            import_episodes: false,
                            import_plus_titles: true,
                        }),
                        for_node_owner: true,
                        scan_tokens: vec![ScanToken {
                            account_id: "a".into(),
                            sync_token: "t".into(),
                        }],
                        refresh_kept_elsewhere: vec!["a".into()],
                        account_permissions: vec![AccountPermissionGrant {
                            account_id: "a".into(),
                            permission: "device".into(),
                            service: "one.example".into(),
                        }],
                        trace_parent: Some(
                            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into(),
                        ),
                    },
                    fence: 2,
                    lease_secs: 60,
                    sealed_secrets: Some("x".into()),
                    plugin_keys: vec!["store".into()],
                    source_plugin_key: Some("store".into()),
                    resumed: false,
                },
                "work",
            ),
            (
                Body::Claim {
                    item: ITEM_JOB.into(),
                    class: None,
                    filter: Some(ClaimFilter {
                        kinds: vec!["scan".into()],
                        plugins: vec!["store".into()],
                        scope: ClaimScope::AllMembers,
                    }),
                },
                "claim",
            ),
            (
                Body::Release {
                    job_id: job_id(),
                    fence: 2,
                    reason: "awaiting_host_consent".into(),
                },
                "release",
            ),
            (Body::DeploymentsList { after: None }, "deployments.list"),
            (
                Body::Deployments {
                    items: vec![RemoteDeployment {
                        deployment_id: "d".into(),
                        instance_id: "i".into(),
                        plugin_key: "store".into(),
                        desired: "present".into(),
                        revision: 1,
                        default_instance: true,
                        version: None,
                    }],
                    next: Some("d".into()),
                },
                "deployments",
            ),
            (
                Body::InstanceConfigGet {
                    instance_id: "i".into(),
                },
                "instance.config",
            ),
            (
                Body::InstanceConfig {
                    instance_id: "i".into(),
                    revision: 3,
                    config: serde_json::json!({"region": "us"}),
                    sealed_secrets: None,
                    secrets_withheld: true,
                },
                "instance_config",
            ),
            (
                Body::Observation {
                    deployment_id: "d".into(),
                    status: "error".into(),
                    detail: "awaiting_host_consent".into(),
                    applied_config_revision: None,
                },
                "observation",
            ),
            (
                Body::Resumed {
                    renewed: Vec::new(),
                    lost: vec![HeldFence {
                        kind: ITEM_JOB.into(),
                        id: job_id(),
                        fence: 1,
                    }],
                    unchecked: Vec::new(),
                    lease_secs: None,
                },
                "resumed",
            ),
        ] {
            let text = Frame::new("3", body.clone()).to_text();
            assert!(text.contains(&format!(r#""type":"{tag}""#)), "{text}");
            assert_eq!(Frame::parse(&text).unwrap().body, body);
        }
        for (body, tag) in [
            (
                Body::ScanResults {
                    job_id: job_id(),
                    fence: 2,
                    plugin_key: "store".into(),
                    batch: 1,
                    books: vec![serde_json::json!({"productId": "p"})],
                },
                "scan.results",
            ),
            (
                Body::ScanAccepted {
                    batch: 1,
                    upserted: 1,
                },
                "scan.accepted",
            ),
            (
                Body::ScanRemoved {
                    job_id: job_id(),
                    fence: 2,
                    plugin_key: "store".into(),
                    account_id: "a".into(),
                    batch: 1,
                    product_ids: vec!["p".into()],
                },
                "scan.removed",
            ),
            (
                Body::ScanPassEnd {
                    job_id: job_id(),
                    fence: 2,
                    plugin_key: "store".into(),
                    account_id: "a".into(),
                    sync_token: "hd1.abc".into(),
                    complete: false,
                    full: false,
                },
                "scan.pass_end",
            ),
            (
                Body::AcquirePlan {
                    job_id: job_id(),
                    fence: 2,
                    after: Some("b".into()),
                },
                "acquire.plan",
            ),
            (
                Body::AcquireTargets {
                    targets: vec![AcquireTarget {
                        holding_id: "b".into(),
                        plugin_key: "store".into(),
                        account_id: "a".into(),
                        title: TargetTitle {
                            product_id: "p1".into(),
                            source: "store".into(),
                            marketplace: "us".into(),
                            asin: None,
                            isbn: Some("9780000000001".into()),
                            title: "Dune".into(),
                            subtitle: None,
                            authors: Some("Frank Herbert".into()),
                            narrators: None,
                            series: None,
                            series_index: None,
                            series_product_id: None,
                            publisher: None,
                            categories: None,
                            length_minutes: Some(1260),
                            is_abridged: false,
                            content_kind: "book".into(),
                            purchased_at: None,
                            published_at: Some("1965-08-01T00:00:00+00:00".into()),
                        },
                        parent: None,
                        call_number: Some(CallNumber::try_from("abc12345".to_string()).unwrap()),
                        parent_call_number: None,
                        destinations: Some(vec!["local".into()]),
                    }],
                    destinations: vec![PlanDestination {
                        id: "local".into(),
                        options: serde_json::json!({}),
                    }],
                    next: Some("b".into()),
                },
                "acquire.targets",
            ),
            (
                Body::UploadGranted {
                    upload_id: "u".into(),
                    sealed_token: "x".into(),
                    expires_in_secs: 3600,
                },
                "upload.granted",
            ),
            (
                Body::CatalogBegin {
                    share_books: true,
                    include_branches: false,
                },
                "catalog.begin",
            ),
            (
                Body::CatalogSession {
                    fence: 3,
                    cursor: "c".into(),
                    ancestry: vec!["lib-a".into()],
                    destinations: vec!["local".into()],
                    wanted: vec![
                        crate::CatalogRef {
                            store: "audible".into(),
                            product_id: "B1".into(),
                            marketplace: String::new(),
                        },
                        crate::CatalogRef {
                            store: "audible".into(),
                            product_id: "B1".into(),
                            marketplace: "uk".into(),
                        },
                    ],
                    members_books: true,
                },
                "catalog.session",
            ),
            (
                Body::CatalogSync {
                    fence: 3,
                    batch: 1,
                    cursor: "c2".into(),
                    done: true,
                    titles: vec![crate::CatalogTitle {
                        store: "audible".into(),
                        product_id: "B1".into(),
                        marketplace: "us".into(),
                        metadata: crate::CatalogMetadata {
                            title: "T".into(),
                            ..crate::CatalogMetadata::default()
                        },
                        primary_key: "T/T.m4b".into(),
                        pdf_key: None,
                        files: vec![crate::CatalogFile {
                            key: "T/T.m4b".into(),
                            size: 1,
                            content_type: None,
                            version: None,
                        }],
                    }],
                },
                "catalog.sync",
            ),
            (
                Body::CatalogAccepted {
                    batch: 1,
                    upserted: 1,
                    skipped: 0,
                    wanted: Vec::new(),
                },
                "catalog.accepted",
            ),
            (
                Body::CatalogOffer {
                    fence: 3,
                    store: "audible".into(),
                    product_id: "B1".into(),
                    marketplace: "uk".into(),
                    digest: "d".into(),
                    files: Vec::new(),
                },
                "catalog.offer",
            ),
        ] {
            let text = Frame::new("4", body.clone()).to_text();
            assert!(text.contains(&format!(r#""type":"{tag}""#)), "{text}");
            assert_eq!(Frame::parse(&text).unwrap().body, body);
        }
        assert_eq!(
            Frame::parse(r#"{"v":2,"id":"2","type":"auth","sig":"x"}"#),
            Err(FrameError::Version(2))
        );
        assert_eq!(Frame::parse("[]"), Err(FrameError::Malformed));
        let huge = format!(
            r#"{{"v":1,"id":"{}","type":"auth","sig":""}}"#,
            "x".repeat(MAX_FRAME_BYTES)
        );
        assert_eq!(Frame::parse(&huge), Err(FrameError::TooLarge));
    }

    #[test]
    fn a_catalog_session_from_an_older_library_asks_for_no_members_books() {
        let older =
            Frame::parse(r#"{"v":1,"id":"1","type":"catalog.session","fence":2,"cursor":"c"}"#)
                .unwrap();
        let Body::CatalogSession { members_books, .. } = older.body else {
            panic!("expected a catalog session: {older:?}");
        };
        assert!(!members_books);
    }

    #[test]
    fn a_secret_update_carries_only_a_sealed_value() {
        let owner_secret = [3u8; 32];
        let secret_ref = SecretRef {
            kind: "source_auth".into(),
            provider: "store".into(),
            account_id: "acct".into(),
            name: "acct.auth".into(),
        };
        let sealed_value = crate::seal_secret_update(
            &crate::box_public_key(&owner_secret),
            &[4; 32],
            "node",
            "scan-1",
            2,
            &secret_ref,
            b"refreshed-token",
        )
        .unwrap();
        let update = Frame::new(
            "9",
            Body::SecretUpdate {
                job_id: "scan-1".into(),
                fence: 2,
                secret_ref: secret_ref.clone(),
                sealed_value,
            },
        );
        let text = update.to_text();
        assert!(text.contains(r#""type":"secret.update""#), "{text}");
        assert!(text.contains(r#""ref":{"#), "{text}");
        assert!(!text.contains("refreshed-token"), "{text}");
        let parsed = Frame::parse(&text).unwrap();
        assert_eq!(parsed, update);
        let Body::SecretUpdate { sealed_value, .. } = parsed.body else {
            unreachable!()
        };
        let opened = crate::open_secret_update(
            &owner_secret,
            "node",
            "scan-1",
            2,
            &secret_ref,
            &sealed_value,
        )
        .unwrap();
        assert_eq!(opened.expose(), b"refreshed-token");
        // Bound to the job, fence and ref it was sealed for.
        assert!(crate::open_secret_update(
            &owner_secret,
            "node",
            "scan-1",
            3,
            &secret_ref,
            &sealed_value
        )
        .is_err());
    }

    #[test]
    fn a_deployments_page_must_move_forward() {
        let entry = |id: &str| RemoteDeployment {
            deployment_id: id.into(),
            instance_id: "i".into(),
            plugin_key: "store".into(),
            desired: "present".into(),
            revision: 1,
            default_instance: false,
            version: None,
        };
        let page = [entry("b"), entry("c")];
        assert_eq!(deployments_page_problem(None, &page, None), None);
        assert_eq!(deployments_page_problem(Some("a"), &page, Some("c")), None);
        assert_eq!(deployments_page_problem(Some("a"), &page, Some("d")), None);
        assert_eq!(deployments_page_problem(Some("a"), &[], Some("b")), None);
        assert_eq!(
            deployments_page_problem(Some("b"), &page, None),
            Some("unordered_deployments")
        );
        assert_eq!(
            deployments_page_problem(None, &[entry("c"), entry("c")], None),
            Some("unordered_deployments")
        );
        assert_eq!(
            deployments_page_problem(None, &page, Some("b")),
            Some("invalid_cursor")
        );
        assert_eq!(
            deployments_page_problem(Some("a"), &[], Some("a")),
            Some("invalid_cursor")
        );
    }
}
