//! Database-backed control plane: node identity and typed configuration.
//!
//! Bootstrap material (database target, `master.key`, `node-identity.json`) is
//! read before these rows exist. After enrollment, `core.events` is the
//! authority for `[events]` and `core.output` for the shared `[output]`
//! table. Other `config.toml` sections stay transitional.
//!
//! See `docs/adr/control-plane.md`.
//!
//! # What belongs here
//!
//! The control-plane domains that sit on top of the library store: node
//! identity and enrollment, plugin instances, deployments and placement,
//! job routing, library links, branches, copies, uploads and ingest, and
//! the typed configuration documents other than the two the store itself
//! reads (collections and the patron scope, in
//! `bookclerk_library::config_documents`, re-exported here).
//!
//! This crate depends on `bookclerk-library` and never the other way round.
//! It writes through the store's canonical SQL-v1 batches and named
//! transactions only (the same `clippy.toml` rules as the library). Hosts
//! (`bookclerkd`, the CLI, the plugin host) depend on it; nothing below
//! them does.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// Pre-existing sites that moved here from `bookclerk-library`, grandfathered
// there until fixed: https://github.com/Bookclerk/bookclerk/issues/284.
// They cover only the moved sites: no new site may be added under them
// (AGENTS.md, "Types"); new code uses a narrow allow with its reason.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

// These modules were the library's `control_plane` module until they moved
// into their own crate. The library's items stay reachable at the paths
// the moved files name (`crate::store::LibraryStore`, `crate::error`,
// `crate::entities`, ...) through this import.
#[allow(unused_imports)]
use bookclerk_library::*;

mod account_links;
mod admin_controls;
use bookclerk_library::store_support::artifacts;
pub(crate) use bookclerk_library::store_support::batch;
mod branch_catalog;
mod branch_members_books;
mod branch_requests;
mod cache;
mod carried_accounts;
mod catalog_lookup;
mod clerk_links;
use bookclerk_library::config_documents::collections;
mod connections_request;
mod copies;
mod cron_fires;
mod deployments;
mod destination_filters;
mod download_requests;
mod library_key;
mod library_links;
mod observability;
mod open_titles;
use bookclerk_library::config_documents::documents;
mod enrollment;
mod identity;
mod ingest;
mod ingress;
mod instance_config;
mod instances;
mod intake;
mod intake_items;
mod job_routing;
mod keeper;
use bookclerk_library::store_support::leases;
mod link_copies;
mod link_imports;
use bookclerk_library::store_support::live;
mod listening_goal;
mod member_controls;
pub(crate) use bookclerk_library::store_support::node_queue;
mod node_status;
mod output;
mod ownership;
mod patron_links;
mod patron_sharing;
use bookclerk_library::config_documents::patron_scope;
mod pending_joins;
mod placement;
mod remote_catalog;
mod remote_consents;
mod remote_results;
mod remote_work;
mod requirements_sweep;
mod routing;
mod schemas;
mod secret;
mod semaphore;
mod shared_branches;
mod storage_reach;
mod template;
#[cfg(test)]
mod test_support;
mod theme;
mod trust;
mod uploads;
mod versions;
mod webhooks;
mod window_books;
mod window_search;

use crate::EntityKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub use account_links::{
    account_slot, link_signed_in_account, revoke_account_link, LinkRevoked, SignInLink,
};
pub use admin_controls::{
    admin_control_overrides, admin_may, administrator_switch_allows, assigned_admin_controls,
    change_admin_control_overrides, change_default_admin_controls, default_admin_controls,
    effective_admin_controls, load_default_admin_controls, set_admin_control_overrides,
    set_default_admin_controls, AdminControl, AdminControlOverrides, AdminControls,
    AdminSwitchChoice, AssignedAdminControls, DefaultSwitchChanges, OverrideSwitchChanges,
    ADMIN_CONTROLS_NAMESPACE,
};
pub use artifacts::{load_artifact_blob, put_artifact_blob, MAX_ARTIFACT_BLOB_BYTES};
pub use branch_catalog::{
    accept_catalog_batch, begin_catalog, branch_provenance, branch_title_counts,
    catalog_fence_live, detach_branch_titles, forwardable_branch_title,
    forwardable_branch_title_keys_page, grant_catalog_offer, list_branch_titles,
    listing_from_catalog_title, pending_deliveries, refuse_catalog_title,
    remove_detached_branch_titles, BranchTitle, BranchTitleCounts, CatalogAccept, CatalogBegin,
    CatalogSessionOpened, ForwardableBranchKey, ForwardableBranchTitle, DETACHED_LEFT,
    DETACHED_STOPPED_SHARING, DETACHED_WITHDRAWN, FORWARDABLE_KEYS_MAX_PAGE,
    FULL_CATALOG_PASS_EVERY,
};
pub use branch_members_books::{
    parse_members_books_request, set_branch_members_books, MembersBooksBody, MembersBooksChoice,
};
pub use branch_requests::{
    books_requested_by_link, claim_branch_requests, finish_branch_request, notify_requests_queued,
    parse_branch_request, plan_branch_request, record_link_request, BranchRequestAsk,
    BranchRequestBody, BranchRequestPlan, RequestFinished, REQUEST_ACCEPTED, REQUEST_BRANCH_FAILED,
    REQUEST_LEASE_SECS, REQUEST_NOT_LISTED, REQUEST_WORK_GONE,
};
pub use cache::{
    is_cache_setting_key, load_cache_settings, load_cache_settings_cached, update_cache_settings,
    CacheSettingsV1, CACHE_NAMESPACE, CACHE_SCHEMA_VERSION, CACHE_SETTING_KEYS,
    DEFAULT_CACHE_BUDGET_BYTES, DEFAULT_CACHE_UNVIEWED_DAYS, MAX_CACHE_BUDGET_BYTES,
    MAX_CACHE_UNVIEWED_DAYS, MIN_CACHE_BUDGET_BYTES,
};
pub use carried_accounts::{
    account_share_peers, accounts_to_carry, accounts_to_carry_where, branch_person,
    identity_may_connect_accounts, import_carried_accounts, import_offered_accounts, link_peer,
    member_accounts, member_may_connect_accounts, node_peer, record_accounts_sent,
    record_accounts_sent_to, revoke_unlinked_account, withdraw_person_account, CarriedImport,
    MemberAccount, Withdrawn, SHARE_RECEIVED, SHARE_SENT,
};
pub use catalog_lookup::{
    answer_questions, ask_branches, branch_listing_key, branch_listings_for_works,
    branch_offers_for_works, catalog_listing_always, catalog_listing_opted_out, pending_questions,
    record_answers, set_catalog_listing_opt_out, title_for_request, trusted_branch_owner,
    trusted_branches, works_of_interest, works_of_listings, AnswerReport, AnswersRecorded,
    AskReport, BranchListing, BranchOffer, BRANCH_LISTING_PREFIX, BRANCH_LISTING_TTL,
    LOOKUP_ANSWER_TTL, LOOKUP_RESEND,
};
pub use clerk_links::{
    clerk_card_person_link, forget_clerk_link, list_clerk_links, load_clerk_card, load_clerk_link,
    record_clerk_link, set_clerk_link_person, sign_out_clerk_link, ClerkLink, ClerkLinkState,
    LibraryCard, NewClerkLink, CLERK_CARD_NAME,
};
pub use collections::{
    collections_revision, library_collections, load_collections, parse_collections_request,
    set_library_collections, LibraryCollection, LibraryCollections, COLLECTIONS_NAMESPACE,
    COLLECTIONS_SCHEMA_VERSION, MAX_COLLECTIONS, MAX_COLLECTIONS_JSON_BYTES,
    MAX_COLLECTION_NAME_BYTES, MAX_COLLECTION_PREFIXES, MAX_COLLECTION_PREFIX_BYTES,
};
pub use connections_request::{
    parse_add_connections_request, parse_disconnect_request, AccountRef, AddConnectionsBody,
    AddConnectionsRequest, DisconnectBody, DisconnectRequest, MAX_ADD_CONNECTIONS,
};
pub use copies::{
    authorize_copy, authorize_playback, open_copy, plan_copy, plan_playback, stored_copy_files,
    stored_copy_files_in, CopyDownload, CopyHolder, CopyListing, CopyPlan, CopyPlanFile,
    CopyPlanned, OpenedCopy, PlaybackPlan, PlaybackRecording, PlaybackTrack, StoredCopyFile,
    COPY_TOKEN_TTL_SECS,
};
pub use cron_fires::{
    claim_cron_fire, ensure_cron_cursor, load_cron_cursor, CronCursor, CronFireClaim,
    CRON_FIRE_MAX_ATTEMPTS,
};
pub use deployments::{
    bounded_observation_detail, delete_plugin_deployment, ensure_plugin_deployment,
    instance_has_deployment, list_all_deployments, list_deployments_for_instance,
    list_deployments_for_node, list_observations_for_deployment, list_present_deployments_for_node,
    load_deployment, load_deployment_for_node, load_observation, present_plugin_keys_for_node,
    replace_plugin_deployment, upsert_observation, DeploymentObservation, DeploymentReplace,
    DeploymentStatus, DesiredState, PluginDeployment, MAX_OBSERVATION_DETAIL_BYTES,
};
pub use destination_filters::{
    destination_filter, destination_filters, destination_key, load_destination_placement,
    set_destination_filter, DestinationPlacementV1, DESTINATION_NAMESPACE,
    DESTINATION_SCHEMA_VERSION,
};
pub use documents::{
    audit_count, change_count, ConfigActor, DocumentKey, ReplaceOutcome, StoredDocument,
    VerifiedLibraryOwner, VerifiedNodeOwner, VerifiedPatronAdministrator, LIBRARY_SCOPE_ID,
    LIBRARY_SCOPE_TYPE, MAX_CONFIGURATION_DOCUMENT_BYTES, NODE_SCOPE_TYPE,
    PLUGIN_INSTANCE_CONFIG_NAMESPACE, PLUGIN_INSTANCE_SCOPE_TYPE,
};
pub use download_requests::{
    parse_download_request, plan_download_request, plan_edition_download, DownloadRequestAsk,
    DownloadRequestBody, DownloadRequestPlan,
};
pub use enrollment::{
    authorized_enrollment_link, check_redeem_request, enrollment_link_brings_accounts,
    format_enrollment_token, list_enrollment_links, load_branch_enrollment, load_node_credential,
    mint_enrollment_link, mint_enrollment_link_after, parse_enrollment_token,
    record_authorized_enrollment_link, record_node_connected, record_node_left,
    redeem_enrollment_link, redeem_enrollment_link_as, revoke_enrollment_link,
    revoke_node_credential, set_branch_enrollment_enabled, verify_library_owner,
    BranchEnrollmentSettings, BranchEnrollmentSettingsV1, EnrolledNode, EnrollmentActor,
    EnrollmentLink, EnrollmentSecret, EnrollmentToken, MintCheck, MintedLink, NodeCredential,
    RedeemProof, RedeemRequest, AUTHORIZED_LINK_CREATED_BY, BRANCH_ENROLLMENT_NAMESPACE,
    BRANCH_ENROLLMENT_SCHEMA_VERSION, DEFAULT_LINK_TTL, ENROLLMENT_TOKEN_PREFIX,
    MAX_LINK_LABEL_BYTES, MAX_LINK_TTL, MIN_LINK_TTL, NODE_PUBLIC_KEY_LEN,
};
pub use identity::{
    current_process_incarnation, encode_node_identity_file, install_node_identity, list_node_ids,
    list_nodes, load_node, load_or_create_node_identity, node_identity, node_identity_path,
    node_target, BranchRelationship, NodeIdentity, NodeKind, NodeRecord, NODE_IDENTITY_FILE,
};
pub use ingest::{
    add_expanded_members, batch_exists, batch_members, cancel_batch, create_intake_batch,
    create_upload_batch, delete_finished_before, final_batches_on, finish_batch,
    first_active_owner, idle_upload_batches, load_batch, load_member, mark_committed,
    parse_upload_manifest, parse_upload_offset, patron_holding_id, record_ingest_acquired,
    record_received, review_items, set_member_outcomes, settle_expansion, staged_bytes,
    start_batch, user_batches, CreateRefusal, ExpandedEntry, IngestBatch, IngestBatchId,
    IngestMember, IngestSource, IngestState, IntakeRef, ManifestError, ManifestFile, MemberOutcome,
    MemberSpec, OutcomeUpdate, ReviewItem, Sha256Hex, StagingQuota, UploadManifest, UploadQuota,
    MAX_BATCH_FILES, MAX_INTAKE_REF_BYTES, MAX_REASON_BYTES,
};
pub use ingress::{
    accept_reported_origin, activate_ingress, deactivate_ingress, ingress_settings,
    load_ingress_settings, record_started, set_ingress_exposure, IngressExposure, IngressSettings,
    OriginReport, INGRESS_NAMESPACE, INGRESS_SCHEMA_VERSION,
};
pub use instance_config::{
    clear_generated_secret, import_instance_config_if_absent, load_instance_config,
    parse_setting_text, reconcile_instance_configs_to_schema, replace_instance_config,
    replace_instance_config_and_secrets, resolve_instance_bindings, resolve_instance_bindings_with,
    seal_instance_secret, set_secret_ref, set_setting, InstanceBindingGrant,
    InstanceConfigDocument, InstanceConfigReplace, InstanceConfigWrite, InstanceSecretRefV1,
    InstanceSecretValue, PluginInstanceConfigV1, PrunedInstanceConfig, RequiredSettings,
    ResolvedInstanceBindings, SettingCell, SettingValue, MAX_INSTANCE_SECRET_BYTES,
    MAX_INSTANCE_SECRET_REFS, MAX_INSTANCE_SETTINGS, MAX_INSTANCE_SETTING_BYTES,
    PLUGIN_INSTANCE_CONFIG_SCHEMA_VERSION,
};
pub use instances::{
    create_node_local_instance, create_plugin_instance, default_instance_for_key,
    delete_plugin_instance, ensure_plugin_instance, find_plugin_instance_by_key,
    list_all_plugin_instances, list_plugin_instances_for_key, load_plugin_instance, PluginInstance,
    PluginInstanceId,
};
pub use intake::{
    intake_key, intake_settings, intake_settings_cached, load_intake_role, set_intake,
    set_intake_at, IntakeRoleV1, INTAKE_NAMESPACE, INTAKE_SCHEMA_VERSION,
};
pub use intake_items::{
    apply_intake_writes, finish_intake_item, intake_item_hash, load_intake_items, CleanupAction,
    CleanupOutcome, CleanupPlan, IntakeFinish, IntakeItemRecord, IntakeWrite, CLEANUP_BACKOFF_MS,
    MAX_CLEANUP_BACKOFF_MS, MAX_INTAKE_ERROR_BYTES,
};
pub use job_routing::{
    account_semaphore, any_deployed_on_database_node, claim_routed_job, class_semaphore,
    common_deployment_nodes, deployed_on_database_node, instance_running_on_database_node,
    instance_semaphore, job_permit_holder_prefix, job_plugin_keys, job_semaphores,
    job_source_plugin_key, node_can_run_job, prefer_metadata_providers, resolve_job_requirements,
    JobClaimFilter, JobClaimLimits, JobClaimRequest, NodeBoundKey, RoutedJobClaim,
    ACCOUNT_SEMAPHORE_LIMIT, ROUTED_CLAIM_CANDIDATES,
};
pub use keeper::{
    adopt_library_sign_in, apply_keeper_update, confirmed_keeping_branch, keeper_reconcile,
    keeping_branch, keeps_for_link, kept_shares, record_pushed_revision, refreshes_wanted_from,
    request_keeper_refresh, sign_in_revision, still_as_received, KeeperUpdate, KeptShare,
    RefreshWanted, SignIn, SourceScopeKeeper,
};
pub use leases::{
    acquire_lease, acquire_lease_on, list_leases, load_lease, load_lease_on, release_lease,
    release_lease_on, renew_lease, renew_lease_on, LeaseFence, LibraryLease, SingletonDuty,
    ENTITY_RECONCILE_LEASE, EVENT_RETENTION_LEASE, JOB_RETENTION_LEASE, KV_EXPIRY_LEASE,
    MIGRATION_LEASE, RECORD_RETENTION_LEASE, SESSION_EXPIRY_LEASE,
};
pub use library_key::{library_identity, LibraryIdentity};
pub use library_links::{
    decode_spki_pin, join_cycle, join_overflows_ancestry, leave_library_link, library_ancestry,
    list_library_links, load_library_link, load_library_link_keys, mark_library_link_revoked,
    parse_job_cap_request, parse_sharing_request, record_library_link, set_library_link_ancestry,
    set_library_link_job_cap, set_library_link_keep_copies, set_library_link_listing,
    set_library_link_person, set_library_link_settings, set_library_link_sharing,
    set_library_link_state, set_library_link_work, CapacityBody, JobCapRequest, LibraryLink,
    LibraryLinkKeys, LibraryLinkSettings, LinkJobCap, NewLibraryLink, SharingBody, SharingRequest,
    LIBRARY_LINK_ACTIVE, LIBRARY_LINK_KEYS_NAME, LIBRARY_LINK_LEFT, LIBRARY_LINK_REVOKED,
};
pub use link_copies::{
    claim_link_copy, keep_link_copies, link_copy_title_ref, link_copy_writer, release_link_copies,
    settle_stale_link_copy, stale_link_copies, CopyTarget, LinkCopyAttempt, LinkCopyClaim,
    StaleLinkCopy, STALE_LINK_COPY_AGE_SECS,
};
pub use link_imports::{
    books_imported_from_link, import_link_title, record_copy_taken_from_link, HeldBookKey,
    LinkImport, LinkImportOutcome, OwnerShareFilter, TakenCopy,
};
pub use listening_goal::{
    set_shared_listening_goal, shared_listening_goal, LISTENING_GOAL_NAMESPACE,
};
pub(crate) use live::{bump, bump_if_any, bump_if_stamped, sea_exec, sea_probe, Bump};
pub use live::{changed_topics, live_revisions, LiveRevision, LiveRevisions, LiveTopic};
pub use member_controls::{
    assigned_member_controls, change_default_member_controls, change_member_control_overrides,
    change_member_control_overrides_for, default_member_controls, effective_controls,
    load_default_member_controls, member_control_overrides, parse_default_controls_patch,
    parse_user_controls_patch, role_follows_default_controls, role_has_controls,
    set_default_member_controls, set_member_control_overrides, set_member_control_overrides_for,
    user_may, AssignedControls, ControlChanges, ControlChoice, ControlOverrides, MemberControl,
    MemberControls, PatchDefaultControls, PatchUserControls, MEMBER_CONTROLS_NAMESPACE,
};
pub use node_queue::{
    is_node_consumer_id, is_valid_node_id, node_consumer_id, node_queue_name, publish_node_message,
    publish_to_all_nodes, NodeMessage, NODE_CONSUMER_PREFIX,
};
pub use node_status::{
    instance_demand, list_node_statuses, load_node_status, next_availability, node_reservations,
    record_deployment_reservation, record_node_heartbeat, BudgetShare, CacheUsage,
    GuestReservation, NodeHeartbeat, NodeSampler, NodeStatus, AVAILABILITY_FULL_PPM,
    AVAILABILITY_TAU, DEFAULT_GUEST_CPU_MILLICORES, DEFAULT_GUEST_MEMORY_BYTES,
    NODE_HEARTBEAT_INTERVAL, NODE_LIVE_INTERVALS,
};
pub use observability::{
    load_observability_settings, replace_observability_settings, ObservabilityReplace,
};
pub use open_titles::{open_store_account, parse_take_title, TakeTitleAsk, TakeTitleBody};
pub use output::{
    import_output_if_absent, is_output_setting_key, load_output, overlay_output, replace_output,
    OutputReplace, OutputSettingsV1, MAX_OUTPUT_REPLACEMENT_RULES, MAX_OUTPUT_TEMPLATE_BYTES,
    OUTPUT_NAMESPACE, OUTPUT_SCHEMA_VERSION, OUTPUT_SETTING_ALIASES, OUTPUT_SETTING_KEYS,
};
pub use ownership::{confirm_branch, nodes_owned_by, set_node_owner, verify_node_owner};
pub use patron_links::{
    finish_signed_out_patron_links, forget_patron_link, hold_patron_links, list_patron_links,
    load_patron_card, load_patron_link, patron_link_refusal, patron_links_of, patron_person_link,
    record_patron_link, sign_out_patron_link, NewPatronLink, PatronLink, PatronLinkHold,
    PatronLinkState, PATRON_CARD_NAME,
};
pub use patron_scope::{
    assigned_patron_scope, default_patron_scope, default_work_scope, load_default_patron_scope,
    parse_default_scope_request, parse_user_scope_request, patron_is_limited,
    replace_default_patron_scope, replace_patron_scope, role_is_scoped, scope_for_user,
    set_default_patron_scope, set_patron_scope, verify_patron_administrator,
    work_scope_for_subject, work_scope_for_user, AssignedScope, ExplicitContent, PatronScope,
    PutDefaultScope, PutUserScope, RuleEffect, ScopeField, ScopeRule, ScopeVersion,
    EXPLICIT_FACET_KEY, MAX_SCOPE_JSON_BYTES, MAX_SCOPE_RULES, MAX_SCOPE_VALUE_BYTES,
    PATRON_SCOPE_NAMESPACE,
};
pub use patron_sharing::{
    change_patron_sharing, parse_patron_sharing_patch, patron_sharing, PatchPatronSharing,
    PatronSharing,
};
pub use pending_joins::{
    create_pending_join, finish_pending_join, open_pending_join, purge_expired_pending_joins,
    take_pending_join, NewPendingJoin, PendingJoin, TakenJoin, MAX_JOIN_NAME_BYTES,
    PENDING_JOIN_TTL,
};
pub use placement::undeploy_instance;
pub use placement::{
    delete_plugin_placement, effective_node_labels, ensure_hand_managed, labels_satisfy,
    list_plugin_placements, live_node_ids, load_plugin_placement, plan_placement,
    put_plugin_placement, schedule_placements, set_node_labels, validate_constraint,
    validate_label, validate_node_label, NodeCandidate, PlacementPlan, PlacementSpec,
    PlacementWrite, PluginPlacement, Replicas, ScheduleReport, MAX_NODE_LABELS,
    MAX_PLACEMENT_CONSTRAINTS, MAX_REPLICAS, NODE_LABEL, SCHEDULER_LEASE, SCHEDULER_LEASE_TTL,
    TARGET_LABEL,
};
pub use remote_catalog::{
    artifact_served_to_node, record_remote_observation, remote_deployments_for_node,
    remote_instance_for_node, RemoteDeploymentEntry, RemoteInstance, RemoteObservation,
};
pub use remote_consents::{
    approve_remote_plugin, approved_remote_payload_digests, list_remote_plugin_consents,
    load_remote_plugin_consent, record_remote_plugin_request, remote_request_digest,
    revoke_remote_plugin, RemoteApproval, RemoteApprover, RemoteArtifactRef, RemotePluginConsent,
    REMOTE_CONSENT_PLATFORM,
};
pub use remote_results::{
    accept_scan_pass_end, accept_scan_removed, accept_scan_results, accept_scan_rows,
    handed_pass_id, handed_sync_token, HandedPassEnd, ScanAccept, ScanSighting,
    MAX_SCAN_RESULT_ROWS,
};
pub use remote_work::{
    claim_remote_job, finish_remote_job, handed_secret_refs, job_secret_refs, lease_owner_node,
    live_remote_job, local_lease_owner, release_remote_job, remote_job_fence, remote_lease_owner,
    renew_remote_job, write_back_job_secret, JobSecret, JobSecretRef, RemoteClaim,
    RemoteClaimSettings, RemoteFinish, RemoteJobClaim, RemoteOutcome, RemoteRenew, WriteBack,
    MAX_WRITE_BACK_BYTES, REMOTE_LEASE_OWNER_PREFIX, SECRETS_UNAVAILABLE,
};
pub use requirements_sweep::{
    sweep_job_requirements, RequirementsSweepReport, REQUIREMENTS_GRACE, REQUIREMENTS_SWEEP_LEASE,
    REQUIREMENTS_SWEEP_LEASE_TTL, UNROUTABLE_ERROR_KIND,
};
pub use routing::{rank_nodes, route_ranks, RouteRank, ROUTE_DEFER_PER_RANK};
pub use schemas::{
    list_plugin_schemas, load_plugin_schema, pin_plugin_schema, pin_version_schema,
    require_plugin_schema, require_storage_instance, schema_fingerprint, stale_against_pin,
    AccountPermissionManifest, PinnedPluginSchema, PluginFamily, SchemaPin, SchemaPinChange,
    SchemaPinOutcome,
};
pub use secret::{align_library_root, load_library_row, LibrarySecret};
pub use semaphore::{
    acquire_permit, acquire_permits, live_permits, permits_held_by, release_permits,
    renew_fenced_lease, renew_permits, semaphore_slot_lease_name, PermitAcquire, SemaphorePermit,
    SemaphoreRequest, MAX_SEMAPHORE_LIMIT, SEMAPHORE_LEASE_PREFIX,
};
pub use shared_branches::{
    library_contents, remove_shared_node, shared_nodes_visible_to, LibraryContents,
};
pub use storage_reach::{storage_reach, StorageReach};
pub use template::{strip_install_state, TemplateStrip};
pub use theme::{
    current_message_theme, current_theme, frozen_theme, message_theme, reset_theme, select_theme,
    selected_theme, ThemeSelection, THEME_NAMESPACE,
};
pub use trust::{
    accounts_owned_by, acquire_titles_of_editions, claimant_may_run, handoff_routed_job,
    job_for_node_owner, job_item_accounts, job_trusted, node_may_claim_job,
    node_may_claim_job_in_scope, node_trust, node_trust_in_scope, plan_acquire,
    plan_connected_scan, plan_fill, plan_scan, remote_node_may_view_job, remote_node_requester,
    AccountKey, Claimant, NodeTrust, ScanRequester, TitleUse,
};
pub use uploads::{
    abort_job_uploads, abort_upload, authorize_upload, commit_copy_offer, copy_offer_scope,
    extend_job_uploads, grant_copy_offer, job_titles, load_upload, mark_discarded,
    record_offer_download, record_upload_file, upload_fence_live, uploads_to_sweep, UploadCommit,
    UploadGrant, UploadSession, UPLOAD_SWEEP_BATCH, UPLOAD_TOKEN_TTL_SECS,
};
pub use versions::{
    activate_version, add_plugin_version, approve_version_grant, clear_install, list_installs,
    list_versions, load_active_version, load_install, load_version, AddVersion, PluginArtifact,
    PluginInstall, PluginVersion, ARTIFACT_BLOB_SCHEME,
};
pub use webhooks::{
    ack_webhook_requests, delete_instance_webhooks, find_webhook, pull_webhook_requests,
    store_webhook_request, waiting_webhook_requests, webhook_url_token, WebhookRequest,
    WebhookStoreOutcome, WebhookTarget, WebhookUrlToken, MAX_WAITING_WEBHOOK_DELIVERIES,
    MAX_WEBHOOK_PULL_PAGE_BYTES,
};
pub use window_books::{
    clear_window_books, discard_window_read, finish_window_read, person_books_page,
    record_window_page, window_books_page, window_read_stamp, window_snapshot,
    window_snapshot_for_links, window_view, WindowEntry, WindowEntryEdition, WindowSnapshot,
    WINDOW_BOOKS_READ,
};
pub use window_search::WindowSearch;

use documents::document;
pub use documents::ConfigurationDocument;
use documents::{import_if_absent, load_document, replace_document};
use identity::heartbeat_process;

use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

/// Namespace for the migrated `[events]` domain.
pub const EVENTS_NAMESPACE: &str = "core.events";

pub use bookclerk_library::config_documents::documents::NODE_RUNTIME_NAMESPACE;

/// Schema version of [`EventsSettingsV1`].
pub const EVENTS_SCHEMA_VERSION: i64 = 1;

/// Schema version of [`NodeRuntimeSettingsV1`].
pub const NODE_RUNTIME_SCHEMA_VERSION: i64 = 1;

/// Upper bound for event retention fields, in days.
pub const MAX_EVENTS_RETENTION_DAYS: u64 = 3650;

/// Upper bound for `[events].concurrency`.
pub const MAX_EVENTS_CONCURRENCY: u32 = 32;

/// Typed `[events]` document, schema version 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct EventsSettingsV1 {
    /// Days to keep acked and rejected deliveries.
    #[schema(example = 30)]
    pub retention_days: u64,
    /// Days to keep dead-lettered deliveries.
    #[schema(example = 90)]
    pub dead_letter_retention_days: u64,
    /// Local delivery workers and the library in-flight cap.
    #[schema(example = 4)]
    pub concurrency: u32,
}

impl EventsSettingsV1 {
    /// Rejects values outside the domain bounds.
    ///
    /// # Errors
    ///
    /// Returns an error when a field is outside its allowed range.
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_EVENTS_RETENTION_DAYS).contains(&self.retention_days) {
            return Err(invalid_events("retention_days must be 1..=3650"));
        }
        if !(1..=MAX_EVENTS_RETENTION_DAYS).contains(&self.dead_letter_retention_days) {
            return Err(invalid_events(
                "dead_letter_retention_days must be 1..=3650",
            ));
        }
        if !(1..=MAX_EVENTS_CONCURRENCY).contains(&self.concurrency) {
            return Err(invalid_events("concurrency must be 1..=32"));
        }
        Ok(())
    }

    /// Copies the transitional `[events]` table, rejecting values the domain forbids.
    ///
    /// # Errors
    ///
    /// Returns an error when the table fails [`Self::validate`].
    pub fn from_config(config: &bookclerk_config::EventsConfig) -> Result<Self> {
        let settings = Self {
            retention_days: config.retention_days,
            dead_letter_retention_days: config.dead_letter_retention_days,
            concurrency: config.concurrency,
        };
        settings.validate()?;
        Ok(settings)
    }

    /// Writes the document onto the in-memory events table.
    pub fn apply_to(&self, config: &mut bookclerk_config::EventsConfig) {
        config.retention_days = self.retention_days;
        config.dead_letter_retention_days = self.dead_letter_retention_days;
        config.concurrency = self.concurrency;
    }
}

/// Typed node-scoped runtime document, schema version 1.
///
/// Desired state for one node, editable from any node in the library: an
/// operator label, and the budget the scheduler may commit on this node.
/// Budgets are shares of the capacity the node detects at heartbeat
/// (CPU cores and memory, the tighter of the machine and its cgroup).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct NodeRuntimeSettingsV1 {
    /// Operator label shown for this node. Empty is allowed.
    #[schema(example = "Living-room server")]
    pub label: String,
    /// Share of detected CPU cores the scheduler may commit to plugin
    /// guests on this node (1..=100).
    #[serde(default = "default_cpu_budget_percent")]
    #[schema(minimum = 1, maximum = 100, example = 80)]
    pub cpu_budget_percent: u8,
    /// Share of detected memory the scheduler may commit (1..=100).
    #[serde(default = "default_memory_budget_percent")]
    #[schema(minimum = 1, maximum = 100, example = 75)]
    pub memory_budget_percent: u8,
    /// False drains the node: the scheduler places nothing new here and
    /// moves its replicas elsewhere. Hand-managed deployments still run.
    #[serde(default = "default_schedulable")]
    #[schema(example = true)]
    pub schedulable: bool,
    /// Disk space, in bytes, this node's image caches may use together,
    /// overriding the library's `core.cache` budget (16 MiB to 1 TiB).
    /// Absent means the library budget applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(
        minimum = 16_777_216_u64,
        maximum = 1_099_511_627_776_u64,
        example = 536_870_912_u64
    )]
    pub cache_budget_bytes: Option<u64>,
    /// False keeps this node's graphics card out of every plugin's jail,
    /// so plugins here compute on the processor. True offers the card to a
    /// plugin that asks for one and is allowed it. A change made on this
    /// node holds for plugins started after its next heartbeat. A change
    /// written through another node waits for the node's cached copy of
    /// this document (kept up to 60 seconds) to expire, then holds from the
    /// following heartbeat; a plugin started in between can still get the
    /// card. A plugin that is already running keeps what it has until it
    /// restarts. A branch of another library reads only its own install's
    /// switch: one set for it in the library it joined does not reach it.
    #[serde(default = "default_gpu")]
    #[schema(example = true)]
    pub gpu: bool,
}

/// Default CPU budget: leave a fifth of the cores to the rest of the node.
pub const DEFAULT_CPU_BUDGET_PERCENT: u8 = 80;

/// Default memory budget: leave a quarter of the memory to the rest of the node.
pub const DEFAULT_MEMORY_BUDGET_PERCENT: u8 = 75;

/// Serde default for [`NodeRuntimeSettingsV1::cpu_budget_percent`].
fn default_cpu_budget_percent() -> u8 {
    DEFAULT_CPU_BUDGET_PERCENT
}

/// Serde default for [`NodeRuntimeSettingsV1::memory_budget_percent`].
fn default_memory_budget_percent() -> u8 {
    DEFAULT_MEMORY_BUDGET_PERCENT
}

/// Serde default for [`NodeRuntimeSettingsV1::schedulable`].
fn default_schedulable() -> bool {
    true
}

/// Serde default for [`NodeRuntimeSettingsV1::gpu`].
fn default_gpu() -> bool {
    true
}

impl NodeRuntimeSettingsV1 {
    /// Empty label, default budgets, schedulable.
    #[must_use]
    pub fn new() -> Self {
        Self {
            label: String::new(),
            cpu_budget_percent: DEFAULT_CPU_BUDGET_PERCENT,
            memory_budget_percent: DEFAULT_MEMORY_BUDGET_PERCENT,
            schedulable: true,
            cache_budget_bytes: None,
            gpu: true,
        }
    }

    /// Rejects control characters, labels longer than 64 bytes, budgets
    /// outside 1..=100, and a cache budget outside 16 MiB..=1 TiB.
    ///
    /// # Errors
    ///
    /// Returns an error when a field is out of range.
    pub fn validate(&self) -> Result<()> {
        if self.label.len() > 64 {
            return Err(invalid_events(
                "node runtime label must be at most 64 bytes",
            ));
        }
        if self.label.chars().any(|ch| ch.is_control()) {
            return Err(invalid_events(
                "node runtime label must not contain control characters",
            ));
        }
        for (name, percent) in [
            ("cpu_budget_percent", self.cpu_budget_percent),
            ("memory_budget_percent", self.memory_budget_percent),
        ] {
            if !(1..=100).contains(&percent) {
                return Err(invalid_events(&format!("{name} must be between 1 and 100")));
            }
        }
        if let Some(bytes) = self.cache_budget_bytes {
            cache::validate_budget("cache_budget_bytes", bytes)?;
        }
        Ok(())
    }
}

impl Default for NodeRuntimeSettingsV1 {
    fn default() -> Self {
        Self::new()
    }
}

/// Identity, secret root, and the authoritative events document for this process.
#[derive(Debug, Clone)]
pub struct ControlPlaneSession {
    /// Registered node.
    pub node: NodeRecord,
    /// Library id from the secret root.
    pub library_id: String,
    /// Authoritative `[events]` document.
    pub events: ConfigurationDocument<EventsSettingsV1>,
    /// Authoritative shared `[output]` document.
    pub output: ConfigurationDocument<OutputSettingsV1>,
    /// This node's runtime document. Other nodes' documents are not included.
    pub node_runtime: ConfigurationDocument<NodeRuntimeSettingsV1>,
}

/// Enrolls this files directory and imports `[events]` and `[output]` when
/// their documents are absent.
///
/// `seed` is the effective `config.toml` plus environment configuration; only
/// its `events` and `output` tables are read, and only for a document that
/// does not exist yet. After this returns, callers must treat
/// [`ControlPlaneSession::events`] and [`ControlPlaneSession::output`] as
/// authority (see [`overlay_core_documents`]). A later TOML load or
/// environment override must not replace them without a compare-and-swap
/// write.
///
/// `scratch_dir` is [`bookclerk_config::Config::download_cache_dir`]: the
/// heartbeat records the byte size of its `acquire` and `acquire-pdf` trees.
///
/// # Errors
///
/// Returns an error when the secret root, library binding, schema, or a core
/// document cannot be established.
pub async fn bootstrap_control_plane(
    store: &LibraryStore,
    files_dir: &Path,
    scratch_dir: &Path,
    password: Option<&str>,
    seed: &bookclerk_config::Config,
) -> Result<ControlPlaneSession> {
    let _identity = identity::load_or_create_node_identity(files_dir)?;
    let secret = align_library_root(store, files_dir, password).await?;
    let identity = identity::bind_library_id(files_dir, &secret.library_id)?;
    let node = heartbeat_process(
        store,
        &identity.node_id,
        &secret.library_id,
        files_dir,
        scratch_dir,
    )
    .await?;
    tracing::info!(
        node_id = %node.node_id,
        logical_cpus = ?node.logical_cpus,
        cpu_max_quota_us = ?node.cpu_max_quota_us,
        cpu_max_period_us = ?node.cpu_max_period_us,
        memory_max_bytes = ?node.memory_max_bytes,
        memory_current_bytes = ?node.memory_current_bytes,
        memory_anon_bytes = ?node.memory_anon_bytes,
        files_dir_free_bytes = ?node.files_dir_free_bytes,
        scratch_bytes = ?node.scratch_bytes,
        "node capacity observation"
    );
    let events = import_events_if_absent(
        store,
        &ConfigActor::Bootstrap,
        &seed.events,
        "bootstrap-core-events",
    )
    .await?;
    let output = import_output_if_absent(
        store,
        &ConfigActor::Bootstrap,
        &seed.output,
        "bootstrap-core-output",
    )
    .await?;
    let node_runtime = import_node_runtime_if_absent(
        store,
        &ConfigActor::Bootstrap,
        &node.node_id,
        &NodeRuntimeSettingsV1::new(),
        &format!("bootstrap-node-runtime-{}", node.node_id),
    )
    .await?;
    Ok(ControlPlaneSession {
        node,
        library_id: secret.library_id,
        events,
        output,
        node_runtime,
    })
}

/// Copies every authoritative library document in `session` onto `config`.
pub fn overlay_core_documents(
    config: &mut bookclerk_config::Config,
    session: &ControlPlaneSession,
) {
    overlay_events(config, &session.events, &session.library_id);
    overlay_output(config, &session.output, &session.library_id);
}

/// Copies the authoritative events document onto `config` for `library_id`.
///
/// Revisions are only comparable within one library. Callers that switch
/// databases pass the new library id explicitly.
pub fn overlay_events(
    config: &mut bookclerk_config::Config,
    events: &ConfigurationDocument<EventsSettingsV1>,
    library_id: &str,
) {
    events.body.apply_to(&mut config.events);
    config.events_revision = Some(events.revision);
    config.events_authority = Some(library_id.to_string());
}

/// Loads the library events document.
///
/// # Errors
///
/// Returns an error when the document is missing, unsupported, or invalid.
pub async fn load_events(store: &LibraryStore) -> Result<ConfigurationDocument<EventsSettingsV1>> {
    let stored = load_document(store, &DocumentKey::library(EVENTS_NAMESPACE))
        .await?
        .ok_or_else(|| LibraryError::not_found(EntityKind::Configuration, "core.events"))?;
    parse_events(stored)
}

/// Inserts `[events]` when the library document is absent.
///
/// An existing document is parsed and returned without reading the seed, so an
/// obsolete or out-of-range TOML/environment value cannot fail startup.
///
/// # Errors
///
/// Returns an error when the stored document is invalid, or when the document
/// is absent and the seed is invalid or the actor may not import.
pub async fn import_events_if_absent(
    store: &LibraryStore,
    actor: &ConfigActor,
    seed: &bookclerk_config::EventsConfig,
    operation_id: &str,
) -> Result<ConfigurationDocument<EventsSettingsV1>> {
    let key = DocumentKey::library(EVENTS_NAMESPACE);
    if let Some(existing) = load_document(store, &key).await? {
        return parse_events(existing);
    }
    let body = match EventsSettingsV1::from_config(seed) {
        Ok(body) => body,
        Err(err) => {
            // A concurrent initializer may have committed while this seed was
            // rejected. The stored document wins; the seed is not applied.
            if let Some(existing) = load_document(store, &key).await? {
                return parse_events(existing);
            }
            return Err(err);
        }
    };
    let json = serde_json::to_string(&body)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    let stored = import_if_absent(
        store,
        actor,
        &key,
        EVENTS_SCHEMA_VERSION,
        &json,
        operation_id,
    )
    .await?;
    parse_events(stored)
}

/// Replaces the library events document.
///
/// # Errors
///
/// Returns an error when validation, authorization, or the compare-and-swap fails.
pub async fn replace_events(
    store: &LibraryStore,
    actor: &ConfigActor,
    expected_revision: i64,
    body: &EventsSettingsV1,
    operation_id: &str,
) -> Result<EventsReplace> {
    body.validate()?;
    let json = serde_json::to_string(body)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    match replace_document(
        store,
        actor,
        &DocumentKey::library(EVENTS_NAMESPACE),
        EVENTS_SCHEMA_VERSION,
        expected_revision,
        &json,
        operation_id,
    )
    .await?
    {
        ReplaceOutcome::Applied(stored) => Ok(EventsReplace::Applied(parse_events(stored)?)),
        ReplaceOutcome::Conflict { current_revision } => {
            Ok(EventsReplace::Conflict { current_revision })
        }
        ReplaceOutcome::Replayed { revision } => Ok(EventsReplace::Replayed { revision }),
    }
}

/// Outcome of [`replace_events`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventsReplace {
    /// The new document is committed.
    Applied(ConfigurationDocument<EventsSettingsV1>),
    /// `expected_revision` was not current. The stored document is unchanged.
    Conflict {
        /// Revision currently stored.
        current_revision: i64,
    },
    /// This operation id already committed at `revision`.
    Replayed {
        /// Revision of the original commit.
        revision: i64,
    },
}

/// Loads one node's runtime document.
///
/// # Errors
///
/// Returns an error when the document is missing, unsupported, or invalid.
pub async fn load_node_runtime(
    store: &LibraryStore,
    node_id: &str,
) -> Result<ConfigurationDocument<NodeRuntimeSettingsV1>> {
    let stored = load_document(store, &DocumentKey::node(node_id, NODE_RUNTIME_NAMESPACE))
        .await?
        .ok_or_else(|| {
            LibraryError::not_found(
                EntityKind::Configuration,
                format!("node.runtime of node {node_id}"),
            )
        })?;
    parse_node_runtime(stored)
}

/// [`load_node_runtime`] answered from memory while no control-plane
/// write committed here and the read is fresh
/// (`load_document_cached`): for the heartbeat, which reads it
/// on every beat.
///
/// # Errors
///
/// As [`load_node_runtime`].
pub async fn load_node_runtime_cached(
    store: &LibraryStore,
    node_id: &str,
) -> Result<ConfigurationDocument<NodeRuntimeSettingsV1>> {
    let stored =
        documents::load_document_cached(store, &DocumentKey::node(node_id, NODE_RUNTIME_NAMESPACE))
            .await?
            .ok_or_else(|| {
                LibraryError::not_found(
                    EntityKind::Configuration,
                    format!("node.runtime of node {node_id}"),
                )
            })?;
    parse_node_runtime(stored)
}

/// Inserts a node runtime document when it is absent.
///
/// # Errors
///
/// Returns an error when the body is invalid or the actor may not import.
pub async fn import_node_runtime_if_absent(
    store: &LibraryStore,
    actor: &ConfigActor,
    node_id: &str,
    body: &NodeRuntimeSettingsV1,
    operation_id: &str,
) -> Result<ConfigurationDocument<NodeRuntimeSettingsV1>> {
    body.validate()?;
    let json = serde_json::to_string(body)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    let stored = import_if_absent(
        store,
        actor,
        &DocumentKey::node(node_id, NODE_RUNTIME_NAMESPACE),
        NODE_RUNTIME_SCHEMA_VERSION,
        &json,
        operation_id,
    )
    .await?;
    parse_node_runtime(stored)
}

/// Replaces one node's runtime document.
///
/// # Errors
///
/// Returns an error when validation, authorization, or the compare-and-swap fails.
pub async fn replace_node_runtime(
    store: &LibraryStore,
    actor: &ConfigActor,
    node_id: &str,
    expected_revision: i64,
    body: &NodeRuntimeSettingsV1,
    operation_id: &str,
) -> Result<NodeRuntimeReplace> {
    body.validate()?;
    let json = serde_json::to_string(body)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    match replace_document(
        store,
        actor,
        &DocumentKey::node(node_id, NODE_RUNTIME_NAMESPACE),
        NODE_RUNTIME_SCHEMA_VERSION,
        expected_revision,
        &json,
        operation_id,
    )
    .await?
    {
        ReplaceOutcome::Applied(stored) => {
            Ok(NodeRuntimeReplace::Applied(parse_node_runtime(stored)?))
        }
        ReplaceOutcome::Conflict { current_revision } => {
            Ok(NodeRuntimeReplace::Conflict { current_revision })
        }
        ReplaceOutcome::Replayed { revision } => Ok(NodeRuntimeReplace::Replayed { revision }),
    }
}

/// Applies `edit` to a node's runtime document (creating it with defaults
/// when the node never wrote one) under compare-and-swap, retrying a few
/// times on a concurrent edit. Budgets reach the scheduler with the node's
/// next heartbeat.
///
/// # Errors
///
/// Returns an error when the actor may not write, the edited body is
/// invalid, or the document keeps changing underneath.
pub async fn update_node_runtime(
    store: &LibraryStore,
    actor: &ConfigActor,
    node_id: &str,
    edit: impl Fn(&mut NodeRuntimeSettingsV1),
) -> Result<ConfigurationDocument<NodeRuntimeSettingsV1>> {
    for attempt in 0..4 {
        let current = match load_node_runtime(store, node_id).await {
            Ok(document) => document,
            Err(LibraryError::NotFound(_)) => {
                import_node_runtime_if_absent(
                    store,
                    actor,
                    node_id,
                    &NodeRuntimeSettingsV1::new(),
                    &format!("node-runtime-default-{node_id}"),
                )
                .await?
            }
            Err(err) => return Err(err),
        };
        let mut body = current.body.clone();
        edit(&mut body);
        if body == current.body {
            return Ok(current);
        }
        let operation_id = format!(
            "node-runtime-{node_id}-{}-{attempt}-{}",
            current.revision,
            uuid::Uuid::new_v4().simple()
        );
        match replace_node_runtime(
            store,
            actor,
            node_id,
            current.revision,
            &body,
            &operation_id,
        )
        .await?
        {
            NodeRuntimeReplace::Applied(document) => return Ok(document),
            NodeRuntimeReplace::Conflict { .. } | NodeRuntimeReplace::Replayed { .. } => {}
        }
    }
    Err(LibraryError::Conflict(format!(
        "node.runtime for {node_id} kept changing; retry"
    )))
}

/// Outcome of [`replace_node_runtime`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeRuntimeReplace {
    /// The new document is committed.
    Applied(ConfigurationDocument<NodeRuntimeSettingsV1>),
    /// `expected_revision` was not current.
    Conflict {
        /// Revision currently stored.
        current_revision: i64,
    },
    /// This operation id already committed at `revision`.
    Replayed {
        /// Revision of the original commit.
        revision: i64,
    },
}

/// Parses a stored `core.events` row, failing closed on an unknown schema.
fn parse_events(stored: StoredDocument) -> Result<ConfigurationDocument<EventsSettingsV1>> {
    if stored.schema_version != EVENTS_SCHEMA_VERSION {
        return Err(documents::unsupported(
            EVENTS_NAMESPACE,
            stored.schema_version,
        ));
    }
    let body: EventsSettingsV1 = serde_json::from_str(&stored.document_json)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    body.validate()?;
    Ok(document(stored, body))
}

/// Parses a stored `node.runtime` row, failing closed on an unknown schema.
fn parse_node_runtime(
    stored: StoredDocument,
) -> Result<ConfigurationDocument<NodeRuntimeSettingsV1>> {
    if stored.schema_version != NODE_RUNTIME_SCHEMA_VERSION {
        return Err(documents::unsupported(
            NODE_RUNTIME_NAMESPACE,
            stored.schema_version,
        ));
    }
    let body: NodeRuntimeSettingsV1 = serde_json::from_str(&stored.document_json)
        .map_err(|err| LibraryError::Invalid(format!("invalid configuration: {err}")))?;
    body.validate()?;
    Ok(document(stored, body))
}

/// Error for an events or node-runtime value outside the domain bounds.
fn invalid_events(detail: &str) -> LibraryError {
    LibraryError::Invalid(format!("invalid configuration: {detail}"))
}

#[cfg(test)]
mod account_links_tests;
#[cfg(test)]
mod backend_migrate_tests;
#[cfg(test)]
mod carried_accounts_tests;
#[cfg(test)]
mod cron_fires_tests;
#[cfg(test)]
mod enrollment_tests;
#[cfg(test)]
mod host_event_tests;
#[cfg(test)]
mod instance_tests;
#[cfg(test)]
mod job_routing_tests;
#[cfg(test)]
mod keeper_tests;
#[cfg(test)]
mod leases_tests;
#[cfg(test)]
mod output_tests;
#[cfg(test)]
mod placement_tests;
#[cfg(test)]
mod remote_work_tests;
#[cfg(test)]
mod requirements_sweep_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trust_tests;
