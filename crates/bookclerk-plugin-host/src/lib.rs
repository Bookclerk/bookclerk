//! External plugin host for Bookclerk (`bookclerk-plugin-host`).
//!
//! Discovers staged guests under `$BOOKCLERK_FILES_DIR/plugins/` and spawns
//! them over the Workers RPC ABI through the mandatory `bookclerk-workerd`
//! front door (`api_version = 3` Cap'n Proto on stdio).
//!
//! Production hosts never link ordinary plugin implementation crates.
//! First-party storefronts (Audible, Libro.fm, …) are staged guests, the
//! same path third-party plugins use. Database adapters own physical
//! lowering behind the typed `databaseAdapter` capability (`openSession`,
//! `dropUnit`); production hosts do not link `bookclerk-plugin-database-*`
//! crates to perform product behavior.
//!
//! External plugins are **untrusted** relative to the host: the host never
//! passes `library.db` / `master.key` / the files-dir root, clears
//! secret-bearing env on spawn, and mediates credentials + library upserts.
//! Operators must `bookclerk plugins approve` domains/bindings before enable;
//! the same covering grant is required again at every external spawn and at
//! privileged delivery points (`config` / `secrets` / `work_fs` / `oauth`).
//! Durable identity is provenance-qualified `PluginKey`;
//! the manifest `id` is a display / CLI alias.
//!
//! Host binaries should depend on **this** crate for registration — not on
//! individual store crates.
//!
//! # Guest SDK
//!
//! Third-party Rust plugins should depend on [`bookclerk_plugin_sdk`], not this
//! crate. This host crate re-exports the protocol types for in-tree convenience.
//!
//! See `docs/plugins/README.md`, `docs/adr/plugin-workers-rpc-workerd.md`, and
//! `docs/plugins/registry.md`.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

#[cfg(test)]
mod deployment_reconcile_tests;
#[cfg(test)]
mod enrollment_tests;

/// Serializes tests that install or rely on the process-wide cached DEK.
///
/// Control-plane bootstrap and `configure_master_key` replace that DEK, and a
/// sealed secret only unseals under the key that sealed it. Every test that
/// bootstraps a control plane, configures a master key, or seals and later
/// unseals secrets holds this one lock, so no test can swap the key between
/// another test's seal and unseal.
#[cfg(test)]
static PROCESS_DEK_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

mod activation;
mod activity_binding;
mod ai_binding;
mod authority;
mod bucket_binding;
mod bundled_platform;
mod call_scope;
mod call_window;
mod consent;
mod crates_io;
mod db_stream;
mod deployment;
mod describe_record;
mod destinations;
mod discover;
mod enrollment;
mod error;
mod event_publisher;
pub mod gpu;
mod host;
mod host_control_plane;
mod host_grants;
mod host_paths;
mod ingress;
mod install;
mod install_preflight;
mod instance_bindings;
mod jail;
mod kv_binding;
mod library_binding;
mod manifest;
pub mod metrics_dataset;
mod model_delivery;
mod no_follow;
mod notify_raiser;
mod on_demand;
mod on_demand_source;
mod on_demand_storage;
mod provisioning;
mod python_snapshot;
mod queue_producer;
mod registry;
mod remote_consent;
mod rpc;
mod rpc_session;
mod setting_grants;
mod socket_broker;
mod spawn_plan;
mod spawn_stdio;
mod storage_intent;
mod themes;
mod user_poll;
mod vat_admission;
mod vat_stop;
mod webhook_binding;
/// The public webhook route's sans-IO request checks.
pub use bookclerk_workerd::webhook_request;

pub use bookclerk_plugin_sdk::protocol;
pub use bookclerk_plugin_sdk::{
    methods, CatalogHit, CliArg, CliArgKind, CliArgSpec, CliCommandSpec, CliInvokeParams,
    CliInvokeResult, CliSchema, EventPollResult, ExpandCandidatesParams, ExternalUser,
    FetchTitleParams, FetchedFileRole, FetchedStream, ListeningProgress, LoginCompleteParams,
    LoginParams, LoginResult, LoginStartResult, PlainFetch, PluginDescribe, PurchaseHint,
    PurchaseHintParams, ScanBook, ScanPage, ScanParams, SearchCatalogParams, SourceAccount,
    SyncListeningResult, PRODUCT_API_VERSION, PROTOCOL_NAME,
};

pub use activation::OnDemandStatus;
pub use activity_binding::{set_web_app_origin, PATRON_LINK_PATH};
pub use ai_binding::{AI_BINDING_RUN_TIMEOUT, AI_ITEMS_PER_MINUTE};
pub use authority::{
    apply_grant_store, authority_revision, fence_plugin_key, fence_stale_grant_revisions,
    fence_stale_sessions, is_fenced, live_session_count, notify_grants_changed,
    reconcile_grants_from_disk, register_session, register_session_revisions,
    register_session_with_shutdown, spawn_grant_watcher, subscribe_grant_changes,
    unregister_session, watch_grants_loop, SessionShutdown, GRANT_WATCH_INTERVAL,
};
pub use bookclerk_plugin_catalog::host_bookclerk_target;
pub use bookclerk_plugin_manifest::{
    derive_setting_destination, DestinationScope, Scope, ScopeRequest, SettingDestination, TcpGrant,
};
pub use bookclerk_plugin_sdk::{JobCheckpoint, JobInvocationLease, JobOutcome};
pub use bucket_binding::{
    bucket_cycle, BucketBackends, BucketDestination, BucketInstance, HostBuckets,
};
pub use bundled_platform::install_bundled_platform_plugins;
pub use consent::{
    active_processes_for, ai_task_grant, bucket_grant, consent_request, consent_request_alias,
    consent_summary, cores_to_percent, cron_grant, database_binding_name, effective_cpu_cores,
    effective_cpu_rate_percent, effective_disk_budget_bytes, effective_disk_mib,
    effective_extra_processes, effective_grant, effective_memory_mib, format_cpu_cores,
    gpu_allowed, grant_covers, grant_has_binding, grant_has_gpu, grant_revision,
    grant_within_ceiling, granted_buckets, granted_database_bindings, granted_host_env,
    granted_host_files, granted_jobs_from_manifest, granted_media_hosts, granted_queue_consumers,
    granted_webhook_responders, granted_webhooks, host_cpu_cores_max, host_cpu_rate_max,
    host_env_grant, host_file_grant, host_overlay_config_digest, inject_workerd_grant_env,
    is_platform_envelope, jail_process_overhead, kv_grant, media_host_grant,
    missing_required_scopes, network_compatible, node_logical_cpus, notify_type_grant,
    overlay_host_implied_network, pending_structural, percent_to_cores, queue_consumer_grant,
    queue_producer_grant, reapprove_grant, reasked_scopes, reconcile_host_overlay_authority,
    refuse_scopes, require_binding, require_grant, scope_granted, spawn_config_for_grant,
    spawn_grant, validate_approved_grant, validate_described_capabilities,
    validate_described_config_options, validate_described_media, validated_bucket_targets,
    validated_host_file_targets, webhook_grant, webhook_respond_grant,
    windows_session_active_processes, BucketTarget, EventAccess, PendingStructural, PluginGrant,
    PluginGrantStore, SettingNetworkOverlay, AI_TASK_BINDING_PREFIX, BUCKET_BINDING_PREFIX,
    GRANTS_FILE, GRANT_SCHEMA_VERSION, HOST_ENV_BINDING_PREFIX, HOST_FILE_BINDING_PREFIX,
    KNOWN_HOST_BINDINGS, KV_BINDING_PREFIX, MAX_HOST_FILE_TARGET_LEN, MEDIA_HOST_BINDING_PREFIX,
    NOTIFY_TYPE_BINDING_PREFIX, PENDING_HEADER, PLUGIN_JAIL_ACTIVE_PROCESSES_MAX,
    PLUGIN_JAIL_CPU_CORES_DEFAULT, PLUGIN_JAIL_CPU_RATE_DEFAULT, PLUGIN_JAIL_CPU_RATE_MAX,
    PLUGIN_JAIL_EXTRA_PROCESSES_DEFAULT, PLUGIN_JAIL_EXTRA_PROCESSES_MAX,
    PLUGIN_JAIL_MEMORY_MIB_DEFAULT, PLUGIN_JAIL_MEMORY_MIB_MAX, PLUGIN_STATE_BUDGET_MIB_DEFAULT,
    PLUGIN_STATE_BUDGET_MIB_MAX, QUEUE_CONSUMER_BINDING_PREFIX, QUEUE_PRODUCER_BINDING_PREFIX,
    WEBHOOK_BINDING_PREFIX, WEBHOOK_RESPOND_BINDING_PREFIX, WINDOWS_SESSION_PROCESS_BASELINE,
    WORKERD_GRANT_CPU_MS_ENV, WORKERD_GRANT_DOMAINS_ENV, WORKERD_GRANT_NETWORK_MODE_ENV,
    WORKERD_GRANT_POLICY_ENV, WORKERD_GRANT_SUBREQUESTS_ENV,
};
pub use crates_io::search_crates_io;
pub use db_stream::DbStream;
pub use deployment::{
    load_authorized_local_packages, reconcile_deployment_catalog, reconcile_local_deployments,
    AuthorizedLocalPackages, DeploymentCatalogSnapshot, DeploymentRuntime, DeploymentSpawn,
    LiveDeploymentRuntime, LocalPackage, SpawnHealth, AUTHORIZED_PACKAGE_DIR,
};
pub use destinations::{build_acquire_destinations, build_storage_backend};
pub use discover::{
    discover_plugins, discover_themes, first_party_database_kind, identity_matches_occupancy,
    installed_plugin_names, is_first_party_local_output, is_first_party_local_output_key,
    occupancy_matches_alias, occupancy_names_alias, occupancy_spec, plugin_matches_occupancy,
    plugin_search_dirs, resolve_plugin_ref, resolve_plugin_slot, settings_table,
    settings_table_for, stamp_occupancy_plugin_key, upgrade_unique_alias_occupancy,
    DiscoveredPlugin, DiscoveredTheme, LinkStateDir, PackageOrigin, PluginNaming, StateScope,
};
pub use enrollment::{
    enroll_local_plugins, enroll_one, has_covering_grant, is_bootstrap_only, EnrolledPlugin,
};
pub use error::{ErrorDetails, PluginError, Result};
pub use event_publisher::{
    granted_event_subscriptions, without_identity, EventOutbox, EventReaders, OutboxEventPublisher,
};
pub use host::{
    backup_adapter_id, capture_live_binding_units, database_connect_bindings,
    export_registered_plugin_units, load_external_database, migrate_database_plugin,
    migrate_library_schema, open_library_store, open_library_store_for_plugin,
    restore_plugin_backup_units, storage_role, DatabaseRegistry, DeployedDestination,
    DeployedIntake, DestinationRegistry, DestinationSession, DestinationSettings, ExternalDatabase,
    ExternalIntegration, ExternalSource, HandedPass, HandedPermissions, HandedScan,
    LiveBindingUnits, MigrationPreviewError, PluginDatabases, RefreshLease,
    RefreshedCredentialSink, StorageRole,
};
pub use host_control_plane::{
    allow_credential_login, enroll_node, open_host_control_plane,
    open_host_control_plane_with_store, refresh_present, HostControlPlane, NodeEnrollment,
    PresentDeployment,
};
pub use host_grants::HostGrants;
pub use host_paths::{
    resolve_host_path, scratch_folders, state_files, PathRefusal, ProtectedPaths,
};
pub use ingress::{
    BrokeredOrigin, IngressHost, LibraryOrigin, OriginUpgrade, INGRESS_HEALTH_INTERVAL,
};
pub use install::{
    add_package_version, approve_version_request, earlier_version_grant, enroll_version,
    grant_covers_version, host_artifact, install_plugin_key, install_version, is_sha256_hex,
    materialize_owner_version, materialize_version, open_installed_plugin, packaged_theme,
    sweep_version_cache, version_cache_path, version_cache_root, version_consent_request,
    version_grant, version_is_approved, version_runs_guest, Activate, AddedVersion, InstallRequest,
    InstalledVersion, VersionRequest, VERSION_CACHE_DIR, VERSION_CACHE_GRACE,
};
pub use install_preflight::{
    configured_alias_occupants, install_from_manifest_with_configured_aliases,
    install_local_archive_with_configured_aliases, reject_configured_alias_collision,
};
pub use instance_bindings::{
    binding_grant_flags, prepare_open_for_instance, prepared_open_from_resolved, PreparedOpen,
};
pub use jail::{guest_reservation, host_confinement, plugin_data_dir};
pub use kv_binding::{KvNamespaces, LibraryKvNamespace};
pub use library_binding::{set_library_services, LibraryServices, PluginDownload};
pub use manifest::{
    embedded_logo_api_path, entrypoint_family, logo_content_type, validate_logo,
    BindingCapabilities, CapabilitiesManifest, CredentialSharing, DatabaseBindingManifest,
    Entrypoint, EventConsumer, EventProducer, EventsManifest, JailNetworkNeed, LogoKind,
    ModuleSpec, NamedBinding, NetworkCapabilities, NetworkMode, PluginFamily, PluginManifest,
    PluginRuntimeKind, TriggersManifest, WorkerdLimits, WorkerdRuntimeManifest, ALL_ENTRYPOINTS,
    MAX_EMBEDDED_LOGO_BYTES,
};
pub use model_delivery::{
    ModelDelivery, ModelState, ModelStatus, ModelWant, PluginModels, MODELS_DIR, MODEL_SETTING_KEY,
};
pub use on_demand::{activates_on_demand, OnDemandIntegration, TRIGGER_IDLE_TIMEOUT};
pub use on_demand_source::{
    storefront_activates_on_demand, OnDemandSource, STOREFRONT_IDLE_TIMEOUT,
};
pub use on_demand_storage::{
    storage_activates_on_demand, HeldSession, OnDemandStorage, STORAGE_IDLE_TIMEOUT,
};
pub use provisioning::{
    deprovision_instance, provision_instance, ProvisionRunError, ProvisionToken, PROVISION_TIMEOUT,
};
pub use queue_producer::{OutboxQueueProducer, QueueOutbox};
pub use registry::{
    family_keyword, host_target_triple, validate_plugin_id, BookclerkPackageMetadata,
    PluginCatalogEntry, PluginCrateName, CRATE_NAME_PREFIX, PRODUCT_KEYWORD, REGISTRY_KEYWORD,
};
pub use remote_consent::{
    approve_remote_request, narrow_remote_grant, remembered_scope_denials, remote_consent,
    remote_consent_state, remote_consent_view, remote_platform_auto_approval,
    remote_request_changes, remote_request_within, remote_row_changes, remote_row_consent_state,
    LocalPlatformInstall, RemoteApprovalError, RemoteConsentState, RemoteNarrowing,
};
pub use rpc_session::{
    plugin_instance_key, ExecutorIdentity, GuestDatabaseFactory, LookupKind, PluginSession,
    PluginStorage, RpcBackupOps, SessionServices, HOST_SHARED_ACCOUNT, OPERATOR_ACCOUNT,
};
pub use setting_grants::{
    apply_setting_destinations, approve_setting_destinations, destinations_in_use,
    library_setting_statuses, network_grant_binding, network_settings, setting_grant_statuses,
    InstanceSettingStatuses, SettingDestinationMap, SettingGrantState, SettingGrantStatus,
};
pub use socket_broker::{
    BrokerSockets, LocalInbound, LocalOutbound, LocalSocket, SocketBroker, SocketEvent, SocketSink,
};
pub use spawn_plan::{
    GuestRuntimeKind, SpawnPlan, SpawnTransport, WorkerdFrontDoor, WORKERD_BIN_ENV,
    WORKERD_LAUNCHER_ENV,
};
pub use spawn_stdio::{
    note_spawn_stage, purge_link_plugin_state, recent_spawn_diagnostics,
    retry_abandoned_acl_journals, revoke_plugin_state_before_purge, TEST_CHANNEL_IDENT_ENV,
    TEST_CHANNEL_TAG_FILE, TEST_INJECT_EXTRA_ENDPOINT_ENV, TEST_OBSERVE_EXTRA_ENDPOINT_ENV,
};
pub use themes::{available_themes, use_theme, AvailableTheme};
pub use user_poll::{ON_DEMAND_USER_POLL_INTERVAL, RESIDENT_USER_POLL_INTERVAL};
pub use vat_stop::stop_all_vats;
pub use webhook_binding::{
    set_webhook_public_origin, webhook_public_origin, HostWebhooks, WebhookEndpoint,
};
