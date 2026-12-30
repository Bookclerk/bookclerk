//! Cap'n Proto two-party RPC adapters for the `PluginWorker` root, its
//! exported entrypoints, and the host-served bindings.
//!
//! Public types remain [`crate::Destination`] / [`crate::ByteRange`] streams.
//! Capability table indexes stay inside capnp-rpc. Method results are typed
//! success/error unions; SDKs map `err` onto [`PluginError`].

#![allow(clippy::missing_docs_in_private_items)]
#![allow(clippy::arc_with_non_send_sync)] // capnp stubs are `!Send`; vat is LocalSet.

use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};

use capnp_rpc::{rpc_twoparty_capnp, twoparty, RpcSystem};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, Mutex};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use crate::generated::{
    read_authenticate_user_params, read_brand, read_catalog_detail_params,
    read_catalog_detail_reply, read_catalog_hits_reply, read_cli_invoke_params,
    read_cli_invoke_reply, read_cli_schema, read_cli_schema_reply, read_config_option,
    read_database_adapter_config, read_diagnose_reply, read_download_results_reply,
    read_entity_listing_reply, read_event_poll_reply, read_expand_candidates_params,
    read_external_user_reply, read_fetch_title_params, read_invocation,
    read_list_contributor_params, read_list_deals_params, read_list_episodes_params,
    read_list_series_params, read_list_wanted_titles_params, read_login_complete_params,
    read_login_params, read_login_reply, read_login_start_reply, read_media_download_params,
    read_metadata_chapters_params, read_metadata_chapters_reply, read_metadata_editions_params,
    read_metadata_lookup_params, read_metadata_passages_params, read_metadata_person_params,
    read_metadata_records_reply, read_metadata_search_params, read_plugin_event,
    read_publish_reply, read_purchase_hint_params, read_purchase_hint_reply,
    read_purchase_hints_params, read_purchase_hints_reply, read_quality_offers_params,
    read_quality_offers_reply, read_read_feed_params, read_read_personal_state_params,
    read_refresh_credentials_params, read_refresh_credentials_reply, read_revoke_account_params,
    read_scan_library_params, read_scan_params, read_scan_reply, read_search_catalog_params,
    read_sign_in_request, read_sign_in_response_reply, read_source_accounts_reply,
    read_sync_listening_reply, read_write_personal_state_params, write_authenticate_user_params,
    write_brand, write_catalog_detail_params, write_catalog_detail_reply, write_catalog_hits_reply,
    write_cli_invoke_params, write_cli_invoke_reply, write_cli_schema, write_cli_schema_reply,
    write_config_option, write_database_adapter_config, write_diagnose_reply,
    write_download_results_reply, write_entity_listing_reply, write_episode_page_reply,
    write_event_poll_reply, write_expand_candidates_params, write_external_user_reply,
    write_feed_list_reply, write_feed_page_reply, write_fetch_title_params, write_invocation,
    write_list_contributor_params, write_list_deals_params, write_list_episodes_params,
    write_list_series_params, write_list_wanted_titles_params, write_login_complete_params,
    write_login_params, write_login_reply, write_login_start_reply, write_media_download_params,
    write_metadata_chapters_params, write_metadata_chapters_reply, write_metadata_editions_params,
    write_metadata_editions_reply, write_metadata_lookup_params, write_metadata_passages_params,
    write_metadata_passages_reply, write_metadata_person_params, write_metadata_person_reply,
    write_metadata_records_reply, write_metadata_search_params, write_plugin_event,
    write_publish_reply, write_purchase_hint_params, write_purchase_hint_reply,
    write_purchase_hints_params, write_purchase_hints_reply, write_quality_offers_params,
    write_quality_offers_reply, write_read_feed_params, write_read_personal_state_params,
    write_read_personal_state_reply, write_refresh_credentials_params,
    write_refresh_credentials_reply, write_revoke_account_params, write_scan_library_params,
    write_scan_params, write_scan_reply, write_search_catalog_params, write_sign_in_request,
    write_sign_in_response_reply, write_source_accounts_reply, write_sync_listening_reply,
    write_wanted_titles_reply, write_write_personal_state_params, write_write_personal_state_reply,
    CatalogDetail, CatalogHits, DiagnoseResult, DownloadResult, DownloadResults, EventPollResult,
    Invocation, MediaDownloadParams, MetadataChapters, MetadataChaptersParams, MetadataEditions,
    MetadataEditionsParams, MetadataLookupParams, MetadataPassages, MetadataPassagesParams,
    MetadataPerson, MetadataPersonParams, MetadataRecord, MetadataRecords, MetadataSearchParams,
    PluginEvent, PublishOk, PurchaseHintResult, PurchaseHintsResult, SourceAccounts,
    SyncListeningResult,
};
#[cfg(feature = "host")]
use crate::host_roles::HostAdapterDatabaseSession;
use crate::limits::{
    ScalarLimits, MAX_EVENT_CURSOR_BYTES, MAX_EVENT_PAYLOAD_BYTES, MAX_KV_KEY_BYTES,
    MAX_KV_METADATA_BYTES, MAX_KV_VALUE_BYTES, MAX_LIST_PAGE, MAX_PLUGIN_MIGRATION_OPS,
    MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES, MAX_PLUGIN_MIGRATION_TOTAL_OPS, MAX_SCALAR_BYTES,
    MAX_STREAM_WINDOW_BYTES,
};
use crate::plugin_capnp::{
    adapter_database_session as adapter_database_session_capnp, adapter_session_reply,
    ai_models as ai_models_capnp, ai_runner as ai_runner_capnp, bindings, byte_source,
    cancellation, content_source as content_source_capnp, copy_reply, database as database_capnp,
    describe_reply, destination as dest_iface, domain_event, empty_reply, entrypoints,
    entrypoints_reply, event_batch_reply, event_consumer as event_consumer_capnp,
    event_publisher as event_publisher_capnp, event_read_page, event_read_reply,
    event_read_request, event_result as event_result_capnp, execute_stream_reply, get_reply,
    guest_database as guest_database_capnp, handle_reply, head_reply, health_reply, job_invocation,
    job_outcome, job_runner as job_runner_capnp, kv_namespace as kv_namespace_capnp, list_reply,
    media_downloader as media_downloader_capnp, metadata_files as metadata_files_capnp,
    metadata_provider as metadata_provider_capnp, notification_raiser as notification_raiser_capnp,
    notifier as notifier_capnp, object_metadata, oidc as oidc_capnp, oidc_client_template,
    oidc_clients_reply, open_reply, plugin_cli as plugin_cli_capnp, plugin_describe,
    plugin_migration, plugin_migration_op, plugin_migrations_ok, plugin_migrations_reply,
    plugin_worker, progress_sink, pull_reply, put_reply, queue_consumer as queue_consumer_capnp,
    queue_producer as queue_producer_capnp, remote_library as remote_library_capnp,
    scheduled_handler as scheduled_handler_capnp, source as source_capnp, write_options,
};
#[cfg(feature = "host")]
use crate::plugin_host_capnp::host_adapter_database_session as host_adapter_database_session_capnp;
use crate::roles::{
    AdapterDatabaseSession, AiModels, AiRunner, BindingValues, Bindings, ByteRange, Cancellation,
    ContentSource, Database, Destination, Entrypoints, EventConsumer, EventPublisher,
    GuestDatabase, JobController, JobRunner, KvNamespace, MediaDownloader, MetadataFiles,
    MetadataProvider, NamedKvBinding, NamedQueueBinding, NeverCancel, NotificationRaiser, Notifier,
    Oidc, PluginCli, PluginWorker, ProgressSink, QueueConsumer, QueueProducer, ReadResult,
    RemoteLibrary, ScheduledHandler, Source,
};
use crate::rpc_types::{
    CopyResult, DomainEvent, EventResult, HealthOk, JobCheckpoint, JobInvocation, JobOutcome,
    ListOptions, ListPage, ObjectMetadata, OidcClientTemplate, PluginDescribe, PutResult,
    WriteOptions, MAX_CHECKPOINT_BYTES,
};
use crate::{
    capnp_u32_len, require_plugin_migration_registration, AuthenticateUserParams,
    CatalogDetailParams, CatalogHit, CliInvokeParams, CliInvokeResult, CliSchema, EntityListing,
    EpisodePage, EventReadPage, EventReadRequest, ExpandCandidatesParams, ExternalUser, FeedList,
    FeedPage, FetchTitleParams, ListContributorParams, ListDealsParams, ListEpisodesParams,
    ListSeriesParams, ListWantedTitlesParams, ListeningProgress, LoginCompleteParams, LoginParams,
    LoginResult, LoginStartResult, PlainFetch, PluginError, PluginMigration, PluginMigrationOp,
    PurchaseHint, PurchaseHintParams, PurchaseHintsParams, QualityOffersParams,
    QualityOffersResult, ReadFeedParams, ReadPersonalStateParams, ReadPersonalStateResult,
    RefreshCredentialsParams, RefreshCredentialsResult, Result, RevokeAccountParams,
    ScanLibraryParams, ScanPage, ScanParams, SearchCatalogParams, SignInRequest, SignInResponse,
    SourceAccount, WantedTitles, WritePersonalStateParams, WritePersonalStateResult,
    MAX_PLUGIN_MIGRATION_ID_BYTES,
};

use crate::generated::RoundTripFailure;

/// Maps a guest built before `method` existed (`Unimplemented`) to
/// `unsupported`, so the host treats it like a store that declared nothing.
fn unimplemented_as(method: &str, err: capnp::Error) -> PluginError {
    if err.kind == capnp::ErrorKind::Unimplemented {
        PluginError::unsupported(format!(
            "ContentSource.{method} is not implemented by this guest"
        ))
    } else {
        from_capnp(err)
    }
}

pub(super) fn from_capnp(err: impl std::fmt::Display) -> PluginError {
    PluginError::unavailable(err.to_string())
}

#[cfg(test)]
use bookclerk_plugin_abi_wire::rpc::read_error_details;
pub(super) use bookclerk_plugin_abi_wire::rpc::{
    read_error, read_extensible_config, text_of, write_error, write_extensible_config,
};

/// Reads a text field that must decode exactly, unlike [`text_of`].
///
/// Used where losing the value would change meaning: keys, cursors and
/// preconditions. A text field that is lossily read as empty could turn a
/// conditional write into an unconditional one, or a partial page into a
/// finished one.
///
/// # Errors
///
/// Returns `unavailable` when the pointer is not text and `invalid_params`
/// when the bytes are not UTF-8.
pub(crate) fn strict_text(r: capnp::Result<capnp::text::Reader<'_>>) -> Result<String> {
    r.map_err(from_capnp)?
        .to_string()
        .map_err(|_| PluginError::invalid_params("a text field is not valid UTF-8"))
}

/// Writes the `NETWORK` binding, at most `maxNetworkGrantEntries` per list.
fn write_network_grant(
    mut b: crate::plugin_capnp::network_grant::Builder<'_>,
    grant: &crate::NetworkGrant,
) {
    use crate::plugin_capnp::{SettingGrantState as WireState, SettingNetworkKind as WireKind};
    // Each list holds at most `MAX_NETWORK_GRANT_ENTRIES` after the
    // truncation, so its length always fits a `u32`.
    let list_len = |len: usize| u32::try_from(len).unwrap_or(0);
    let mut grant = grant.clone();
    grant.truncate_to_bound();
    b.set_outbound(grant.outbound);
    let mut domains = b.reborrow().init_domains(list_len(grant.domains.len()));
    for (i, domain) in (0u32..).zip(&grant.domains) {
        domains.set(i, domain.as_str());
    }
    let mut tcp = b.reborrow().init_tcp(list_len(grant.tcp.len()));
    for (i, entry) in (0u32..).zip(&grant.tcp) {
        tcp.set(i, entry.as_str());
    }
    let mut settings = b.init_settings(list_len(grant.settings.len()));
    for (i, setting) in (0u32..).zip(&grant.settings) {
        let mut row = settings.reborrow().get(i);
        row.set_key(&setting.key);
        row.set_network(match setting.network {
            crate::SettingNetwork::Fetch => WireKind::Fetch,
            crate::SettingNetwork::Tcp => WireKind::Tcp,
        });
        row.set_destination(&setting.destination);
        row.set_state(match setting.state {
            crate::SettingGrantState::Approved => WireState::Approved,
            crate::SettingGrantState::Pending => WireState::Pending,
            crate::SettingGrantState::Unset => WireState::Unset,
            crate::SettingGrantState::Invalid => WireState::Invalid,
        });
        row.set_error(&setting.error);
    }
}

/// Reads the `NETWORK` binding; entries past `maxNetworkGrantEntries`, and
/// settings with an unknown enum value, are dropped.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list pointer is malformed.
fn read_network_grant(
    r: crate::plugin_capnp::network_grant::Reader<'_>,
) -> capnp::Result<crate::NetworkGrant> {
    use crate::plugin_capnp::{SettingGrantState as WireState, SettingNetworkKind as WireKind};
    let max = crate::MAX_NETWORK_GRANT_ENTRIES;
    let mut grant = crate::NetworkGrant {
        outbound: r.get_outbound(),
        ..crate::NetworkGrant::default()
    };
    for domain in r.get_domains()?.iter().take(max) {
        grant.domains.push(domain?.to_str()?.to_string());
    }
    for entry in r.get_tcp()?.iter().take(max) {
        grant.tcp.push(entry?.to_str()?.to_string());
    }
    for row in r.get_settings()?.iter().take(max) {
        let network = match row.get_network() {
            Ok(WireKind::Fetch) => crate::SettingNetwork::Fetch,
            Ok(WireKind::Tcp) => crate::SettingNetwork::Tcp,
            Err(_) => continue,
        };
        let state = match row.get_state() {
            Ok(WireState::Approved) => crate::SettingGrantState::Approved,
            Ok(WireState::Pending) => crate::SettingGrantState::Pending,
            Ok(WireState::Unset) => crate::SettingGrantState::Unset,
            Ok(WireState::Invalid) => crate::SettingGrantState::Invalid,
            Err(_) => continue,
        };
        grant.settings.push(crate::SettingNetworkGrant {
            key: row.get_key()?.to_str()?.to_string(),
            network,
            destination: row.get_destination()?.to_str()?.to_string(),
            state,
            error: row.get_error()?.to_str()?.to_string(),
        });
    }
    Ok(grant)
}

/// Writes a bounded [`crate::HostValues`] map as a `List(HostValue)`.
fn write_host_values(
    mut list: capnp::struct_list::Builder<'_, crate::plugin_capnp::host_value::Owned>,
    values: &crate::HostValues,
) {
    for (i, (key, value)) in (0u32..).zip(values) {
        let mut row = list.reborrow().get(i);
        row.set_key(key.as_str());
        row.set_value(value.as_str());
    }
}

/// Reads a `List(HostValue)`, then applies `bound` (the schema limits) so a
/// peer that sent more gets the same entries the sender would keep.
///
/// # Errors
///
/// Returns a capnp error when a row is malformed or not UTF-8.
fn read_host_values(
    list: capnp::struct_list::Reader<'_, crate::plugin_capnp::host_value::Owned>,
    bound: fn(crate::HostValues) -> crate::HostValues,
) -> capnp::Result<crate::HostValues> {
    let mut out = crate::HostValues::new();
    // A well-behaved sender never exceeds the entry caps; reading past a
    // generous multiple of them only wastes memory before `bound` drops it.
    let cap = 2 * crate::MAX_HOST_FILE_ENTRIES.max(crate::MAX_HOST_ENV_ENTRIES);
    for row in list.iter().take(cap) {
        out.insert(
            row.get_key()?.to_str()?.to_string(),
            row.get_value()?.to_str()?.to_string(),
        );
    }
    Ok(bound(out))
}

/// Decodes [`WriteOptions`]; hints read leniently, preconditions strictly.
///
/// # Errors
///
/// Returns [`PluginError`] when `ifMatch` cannot be read, so a precondition
/// is never silently dropped.
fn read_write_options(o: write_options::Reader<'_>) -> Result<WriteOptions> {
    Ok(WriteOptions {
        content_type: {
            let t = o.get_content_type().ok().map(text_of).unwrap_or_default();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        },
        content_length: {
            let n = o.get_content_length();
            if n == 0 {
                None
            } else {
                Some(n)
            }
        },
        sha256: o.get_sha256().ok().and_then(
            |d| {
                if d.is_empty() {
                    None
                } else {
                    Some(d.to_vec())
                }
            },
        ),
        commit_token: {
            let t = o.get_commit_token().ok().map(text_of).unwrap_or_default();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        },
        stage_only: o.get_stage_only(),
        if_match: non_empty(strict_text(o.get_if_match())?),
        if_none_match: o.get_if_none_match(),
    })
}

/// `Some(text)` unless `text` is empty (the wire's "absent").
pub(super) fn non_empty(text: String) -> Option<String> {
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// `Some(n)` unless `n` is zero (the wire's "absent").
pub(super) fn non_zero(n: u64) -> Option<u64> {
    if n == 0 {
        None
    } else {
        Some(n)
    }
}

/// Decodes a [`PutResult`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when a text or data field cannot be read.
pub(crate) fn read_put_result(r: crate::plugin_capnp::put_result::Reader<'_>) -> Result<PutResult> {
    let sha = r.get_sha256().map_err(from_capnp)?;
    Ok(PutResult {
        key: text_of(r.get_key().map_err(from_capnp)?),
        bytes_written: r.get_bytes_written(),
        etag: non_empty(text_of(r.get_etag().map_err(from_capnp)?)),
        sha256: if sha.is_empty() {
            None
        } else {
            Some(sha.to_vec())
        },
        modified_at_ms: non_zero(r.get_modified_at_ms()),
        version_id: non_empty(text_of(r.get_version_id().map_err(from_capnp)?)),
        signature: non_empty(text_of(r.get_signature().map_err(from_capnp)?)),
        condition_checked_first: r.get_condition_checked_first(),
    })
}

fn fill_write_options(mut o: write_options::Builder<'_>, options: &WriteOptions) {
    if let Some(ct) = &options.content_type {
        o.set_content_type(ct);
    }
    if let Some(n) = options.content_length {
        o.set_content_length(n);
    }
    if let Some(sum) = &options.sha256 {
        o.set_sha256(sum);
    }
    if let Some(token) = &options.commit_token {
        o.set_commit_token(token);
    }
    o.set_stage_only(options.stage_only);
    if let Some(tag) = &options.if_match {
        o.set_if_match(tag);
    }
    o.set_if_none_match(options.if_none_match);
}

/// Encodes a [`PutResult`], the inverse of [`read_put_result`].
pub(crate) fn fill_put_result(
    mut out: crate::plugin_capnp::put_result::Builder<'_>,
    put: &PutResult,
) {
    out.set_key(&put.key);
    out.set_bytes_written(put.bytes_written);
    if let Some(etag) = &put.etag {
        out.set_etag(etag);
    }
    if let Some(sum) = &put.sha256 {
        out.set_sha256(sum);
    }
    out.set_modified_at_ms(put.modified_at_ms.unwrap_or(0));
    if let Some(v) = &put.version_id {
        out.set_version_id(v);
    }
    if let Some(sig) = &put.signature {
        out.set_signature(sig);
    }
    out.set_condition_checked_first(put.condition_checked_first);
}

pub(crate) fn fill_metadata(mut b: object_metadata::Builder<'_>, meta: &ObjectMetadata) {
    b.set_key(&meta.key);
    b.set_size(meta.size);
    if let Some(ct) = &meta.content_type {
        b.set_content_type(ct);
    }
    if let Some(etag) = &meta.etag {
        b.set_etag(etag);
    }
    if let Some(sum) = &meta.sha256 {
        b.set_sha256(sum);
    }
    b.set_modified_at_ms(meta.modified_at_ms.unwrap_or(0));
    if let Some(v) = &meta.version_id {
        b.set_version_id(v);
    }
    if let Some(sig) = &meta.signature {
        b.set_signature(sig);
    }
}

/// Decode object metadata from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when a text or data field cannot be read.
pub(crate) fn read_metadata(r: object_metadata::Reader<'_>) -> Result<ObjectMetadata> {
    Ok(ObjectMetadata {
        key: text_of(r.get_key().map_err(from_capnp)?),
        size: r.get_size(),
        content_type: {
            let t = text_of(r.get_content_type().map_err(from_capnp)?);
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        },
        etag: {
            let t = text_of(r.get_etag().map_err(from_capnp)?);
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        },
        sha256: {
            let d = r.get_sha256().map_err(from_capnp)?;
            if d.is_empty() {
                None
            } else {
                Some(d.to_vec())
            }
        },
        modified_at_ms: non_zero(r.get_modified_at_ms()),
        version_id: non_empty(text_of(r.get_version_id().map_err(from_capnp)?)),
        signature: non_empty(text_of(r.get_signature().map_err(from_capnp)?)),
    })
}

/// Encode [`PluginDescribe`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto encoding error when a text or nested field cannot be
/// set.
fn fill_describe(mut b: plugin_describe::Builder<'_>, d: &PluginDescribe) -> capnp::Result<()> {
    b.set_api_version(d.api_version);
    b.set_id(&d.id);
    if let Some(name) = &d.display_name {
        b.set_display_name(name);
    }
    {
        let mut feats = b.reborrow().init_rpc_features(d.rpc_features.len() as u32);
        for (i, f) in d.rpc_features.iter().enumerate() {
            feats.set(i as u32, f);
        }
    }
    let mut lim = b.reborrow().get_scalar_limits()?;
    lim.set_max_scalar_bytes(d.scalar_limits.max_scalar_bytes);
    lim.set_max_stream_window_bytes(d.scalar_limits.max_stream_window_bytes);
    lim.set_max_list_page(d.scalar_limits.max_list_page);
    crate::generated::write_plugin_capabilities(b.reborrow().init_capabilities(), &d.capabilities)?;
    b.set_portal_auth_mode(d.portal_auth_mode.into());
    if let Some(env) = &d.password_env_var {
        b.set_password_env_var(env);
    }
    fill_text_list(
        b.reborrow().init_aliases(u32_len(d.aliases.len())?),
        &d.aliases,
    );
    b.set_sort_key(d.sort_key);
    if let Some(brand) = &d.brand {
        write_brand(b.reborrow().init_brand(), brand)?;
    }
    {
        let mut opts = b
            .reborrow()
            .init_config_options(u32_len(d.config_options.len())?);
        for (i, opt) in d.config_options.iter().enumerate() {
            write_config_option(opts.reborrow().get(i as u32), opt)?;
        }
    }
    write_cli_schema(b.reborrow().init_cli(), &d.cli)?;
    crate::generated::write_catalog_capabilities(b.reborrow().init_catalog(), &d.catalog)?;
    crate::generated::write_media_support(b.reborrow().init_media(), &d.media)?;
    Ok(())
}

/// Cap'n Proto list lengths are `u32`.
///
/// # Errors
///
/// Returns when `len` exceeds `u32::MAX`.
fn u32_len(len: usize) -> capnp::Result<u32> {
    u32::try_from(len)
        .map_err(|_| capnp::Error::failed(format!("list length {len} exceeds UInt32")))
}

/// Copy `items` into an already-sized `List(Text)` builder.
fn fill_text_list(mut list: capnp::text_list::Builder<'_>, items: &[String]) {
    for (i, item) in items.iter().enumerate() {
        list.set(i as u32, item);
    }
}

/// Owned strings of a `List(Text)` reader.
///
/// # Errors
///
/// Returns a Cap'n Proto error when an element is not valid UTF-8.
fn read_text_list(list: capnp::text_list::Reader<'_>) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(list.len() as usize);
    for item in list.iter() {
        out.push(text_of(item.map_err(from_capnp)?));
    }
    Ok(out)
}

/// Decode [`PluginDescribe`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when a text or nested field cannot be read.
fn read_describe(m: plugin_describe::Reader<'_>) -> Result<PluginDescribe> {
    let lim = m.get_scalar_limits().map_err(from_capnp)?;
    let brand = if m.has_brand() {
        let brand = read_brand(m.get_brand().map_err(from_capnp)?).map_err(from_capnp)?;
        if brand.id.is_empty() {
            None
        } else {
            Some(brand)
        }
    } else {
        None
    };
    let config_options = {
        let list = m.get_config_options().map_err(from_capnp)?;
        let mut out = Vec::with_capacity(list.len() as usize);
        for item in list.iter() {
            out.push(read_config_option(item).map_err(from_capnp)?);
        }
        out
    };
    let cli = if m.has_cli() {
        read_cli_schema(m.get_cli().map_err(from_capnp)?).map_err(from_capnp)?
    } else {
        CliSchema::default()
    };
    Ok(PluginDescribe {
        api_version: m.get_api_version(),
        id: text_of(m.get_id().map_err(from_capnp)?),
        display_name: {
            let n = text_of(m.get_display_name().map_err(from_capnp)?);
            if n.is_empty() {
                None
            } else {
                Some(n)
            }
        },
        rpc_features: read_text_list(m.get_rpc_features().map_err(from_capnp)?)?,
        scalar_limits: crate::rpc_types::ScalarLimitsDto {
            max_scalar_bytes: lim.get_max_scalar_bytes(),
            max_stream_window_bytes: lim.get_max_stream_window_bytes(),
            max_list_page: lim.get_max_list_page(),
        },
        capabilities: crate::generated::read_plugin_capabilities(
            m.get_capabilities().map_err(from_capnp)?,
        )
        .map_err(from_capnp)?,
        portal_auth_mode: m.get_portal_auth_mode().map(Into::into).unwrap_or_default(),
        password_env_var: {
            let v = text_of(m.get_password_env_var().map_err(from_capnp)?);
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        },
        aliases: read_text_list(m.get_aliases().map_err(from_capnp)?)?,
        sort_key: m.get_sort_key(),
        brand,
        config_options,
        cli,
        catalog: if m.has_catalog() {
            crate::generated::read_catalog_capabilities(m.get_catalog().map_err(from_capnp)?)
                .map_err(from_capnp)?
        } else {
            crate::generated::CatalogCapabilities::default()
        },
        media: if m.has_media() {
            crate::generated::read_media_support(m.get_media().map_err(from_capnp)?)
                .map_err(from_capnp)?
        } else {
            crate::generated::MediaSupport::default()
        },
    })
}

/// Encode a [`JobOutcome`] union onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto encoding error when a nested field cannot be set.
fn fill_job_outcome(b: job_outcome::Builder<'_>, outcome: &JobOutcome) -> capnp::Result<()> {
    match outcome {
        JobOutcome::Completed {
            message,
            bytes_copied,
        } => {
            let mut c = b.init_completed();
            c.set_message(message);
            c.set_bytes_copied(*bytes_copied);
        }
        JobOutcome::Retryable {
            message,
            retry_after_unix_ms,
        } => {
            let mut c = b.init_retryable();
            c.set_message(message);
            c.set_retry_after_unix_ms(retry_after_unix_ms.unwrap_or(0));
        }
        JobOutcome::Rejected { message } => {
            b.init_rejected().set_message(message);
        }
        JobOutcome::Cancelled { message } => {
            b.init_cancelled().set_message(message);
        }
        JobOutcome::Suspended {
            checkpoint,
            wake_at_unix_ms,
        } => {
            let mut c = b.init_suspended();
            c.set_checkpoint_json(&checkpoint.json);
            c.set_checkpoint_schema_version(checkpoint.schema_version);
            c.set_wake_at_unix_ms(*wake_at_unix_ms);
        }
    }
    Ok(())
}

/// Decode a [`JobOutcome`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when the union is unknown or a nested field cannot
/// be read.
fn read_job_outcome(r: job_outcome::Reader<'_>) -> Result<JobOutcome> {
    match r.which().map_err(from_capnp)? {
        job_outcome::Completed(c) => {
            let c = c.map_err(from_capnp)?;
            Ok(JobOutcome::Completed {
                message: text_of(c.get_message().map_err(from_capnp)?),
                bytes_copied: c.get_bytes_copied(),
            })
        }
        job_outcome::Retryable(c) => {
            let c = c.map_err(from_capnp)?;
            let retry = c.get_retry_after_unix_ms();
            Ok(JobOutcome::Retryable {
                message: text_of(c.get_message().map_err(from_capnp)?),
                retry_after_unix_ms: if retry == 0 { None } else { Some(retry) },
            })
        }
        job_outcome::Rejected(c) => {
            let c = c.map_err(from_capnp)?;
            Ok(JobOutcome::Rejected {
                message: text_of(c.get_message().map_err(from_capnp)?),
            })
        }
        job_outcome::Cancelled(c) => {
            let c = c.map_err(from_capnp)?;
            Ok(JobOutcome::Cancelled {
                message: text_of(c.get_message().map_err(from_capnp)?),
            })
        }
        job_outcome::Suspended(c) => {
            let c = c.map_err(from_capnp)?;
            let json = text_of(c.get_checkpoint_json().map_err(from_capnp)?);
            if json.len() > MAX_CHECKPOINT_BYTES as usize {
                return Err(PluginError::payload_too_large(format!(
                    "checkpoint of {} bytes exceeds {MAX_CHECKPOINT_BYTES}",
                    json.len()
                )));
            }
            Ok(JobOutcome::Suspended {
                checkpoint: JobCheckpoint {
                    schema_version: c.get_checkpoint_schema_version(),
                    json,
                },
                wake_at_unix_ms: c.get_wake_at_unix_ms(),
            })
        }
    }
}

/// Encode a [`JobInvocation`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns a Cap'n Proto encoding error when a text or nested field cannot be
/// set.
fn fill_job_invocation(
    mut b: job_invocation::Builder<'_>,
    invocation: &JobInvocation,
) -> capnp::Result<()> {
    b.set_payload_schema_version(invocation.payload_schema_version);
    b.set_invocation_id(&invocation.invocation_id);
    b.set_command_type(&invocation.command_type);
    b.set_payload_json(&invocation.payload_json);
    b.set_idempotency_key(&invocation.idempotency_key);
    b.set_attempt(invocation.attempt);
    b.set_correlation_id(&invocation.correlation_id);
    if let Some(c) = &invocation.causation_id {
        b.set_causation_id(c);
    }
    b.set_deadline_unix_ms(invocation.deadline_unix_ms);
    if let Some(cp) = &invocation.checkpoint {
        b.set_checkpoint_json(&cp.json);
        b.set_checkpoint_schema_version(cp.schema_version);
    }
    b.set_invocation_sequence(invocation.invocation_sequence);
    if let Some(step) = &invocation.step_id {
        b.set_step_id(step);
    }
    Ok(())
}

/// Decode a [`JobInvocation`] from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when a required field cannot be read.
fn read_job_invocation(r: job_invocation::Reader<'_>) -> Result<JobInvocation> {
    let checkpoint_json = text_of(r.get_checkpoint_json().map_err(from_capnp)?);
    if checkpoint_json.len() > MAX_CHECKPOINT_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "checkpoint of {} bytes exceeds {MAX_CHECKPOINT_BYTES}",
            checkpoint_json.len()
        )));
    }
    let checkpoint = if checkpoint_json.is_empty() && r.get_checkpoint_schema_version() == 0 {
        None
    } else {
        Some(JobCheckpoint {
            schema_version: r.get_checkpoint_schema_version(),
            json: checkpoint_json,
        })
    };
    let causation = text_of(r.get_causation_id().map_err(from_capnp)?);
    Ok(JobInvocation {
        payload_schema_version: r.get_payload_schema_version().max(1),
        invocation_id: text_of(r.get_invocation_id().map_err(from_capnp)?),
        command_type: text_of(r.get_command_type().map_err(from_capnp)?),
        payload_json: text_of(r.get_payload_json().map_err(from_capnp)?),
        idempotency_key: text_of(r.get_idempotency_key().map_err(from_capnp)?),
        attempt: r.get_attempt().max(1),
        correlation_id: text_of(r.get_correlation_id().map_err(from_capnp)?),
        causation_id: if causation.is_empty() {
            None
        } else {
            Some(causation)
        },
        deadline_unix_ms: r.get_deadline_unix_ms(),
        checkpoint,
        invocation_sequence: r.get_invocation_sequence(),
        step_id: {
            let s = text_of(r.get_step_id().map_err(from_capnp)?);
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        },
    })
}

/// Wraps an [`AsyncRead`] as a `ByteSource` capability (pull window = flow control).
pub struct ReadByteSource {
    reader: Arc<Mutex<Pin<Box<dyn AsyncRead + Send>>>>,
    window: u32,
}

impl ReadByteSource {
    /// Builds a source that yields at most `window` bytes per pull.
    #[must_use]
    pub fn new(reader: Pin<Box<dyn AsyncRead + Send>>, window: u32) -> Self {
        Self {
            reader: Arc::new(Mutex::new(reader)),
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
        }
    }
}

impl byte_source::Server for ReadByteSource {
    async fn pull(
        self: Rc<Self>,
        params: byte_source::PullParams,
        mut results: byte_source::PullResults,
    ) -> capnp::Result<()> {
        let max = params.get()?.get_max_bytes();
        let n = (max.min(self.window).max(1)) as usize;
        let mut buf = vec![0u8; n];
        let mut guard = self.reader.lock().await;
        let result = results.get().init_result();
        match AsyncReadExt::read(&mut *guard, &mut buf).await {
            Ok(read) => {
                buf.truncate(read);
                let mut ok = result.init_ok();
                ok.set_chunk(&buf);
                ok.set_done(read == 0);
            }
            Err(err) => {
                write_error(
                    result.init_err(),
                    &PluginError::internal(format!("byte source read: {err}")),
                );
            }
        }
        Ok(())
    }
}

/// Returns a `ByteSource` client that pulls from `reader`.
#[must_use]
pub fn byte_source_from_async_read(
    reader: Pin<Box<dyn AsyncRead + Send>>,
    window: u32,
) -> byte_source::Client {
    capnp_rpc::new_client(ReadByteSource::new(reader, window))
}

/// Pulls `source` into `writer` using bounded windows.
///
/// A failed `ByteSource.pull` is returned as [`PluginError`] — never as a clean
/// EOF. Destinations must abort rather than commit.
///
/// # Errors
///
/// Returns a plugin error when the stream or writer fails.
pub async fn pull_byte_source_to_writer<W: AsyncWrite + Unpin>(
    source: byte_source::Client,
    writer: &mut W,
    window: u32,
) -> Result<u64> {
    let window = window.clamp(1, MAX_STREAM_WINDOW_BYTES);
    let mut total = 0u64;
    loop {
        let mut req = source.pull_request();
        req.get().set_max_bytes(window);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            pull_reply::Ok(ok) => {
                let ok = ok.map_err(from_capnp)?;
                let chunk = ok.get_chunk().map_err(from_capnp)?;
                if !chunk.is_empty() {
                    writer.write_all(chunk).await.map_err(|err| {
                        PluginError::internal(format!("stream write failed: {err}"))
                    })?;
                    total += chunk.len() as u64;
                }
                if ok.get_done() || chunk.is_empty() {
                    break;
                }
            }
            pull_reply::Err(err) => {
                return Err(read_error(err.map_err(from_capnp)?));
            }
        }
    }
    writer
        .flush()
        .await
        .map_err(|err| PluginError::internal(format!("stream flush failed: {err}")))?;
    Ok(total)
}

enum ByteChunk {
    Data(Vec<u8>),
    Eof,
    Err(std::io::Error),
}

struct ByteSourceAsyncRead {
    rx: mpsc::Receiver<ByteChunk>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

impl AsyncRead for ByteSourceAsyncRead {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.done {
            return Poll::Ready(Ok(()));
        }
        if self.pos < self.buf.len() {
            let n = (self.buf.len() - self.pos).min(buf.remaining());
            buf.put_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            if self.pos >= self.buf.len() {
                self.buf.clear();
                self.pos = 0;
            }
            return Poll::Ready(Ok(()));
        }
        match self.rx.poll_recv(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) | Poll::Ready(Some(ByteChunk::Eof)) => {
                self.done = true;
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Some(ByteChunk::Err(err))) => {
                self.done = true;
                Poll::Ready(Err(err))
            }
            Poll::Ready(Some(ByteChunk::Data(chunk))) => {
                self.buf = chunk;
                self.pos = 0;
                self.poll_read(cx, buf)
            }
        }
    }
}

pub(crate) fn async_read_from_byte_source(
    client: byte_source::Client,
    window: u32,
) -> Pin<Box<dyn AsyncRead + Send>> {
    let (tx, rx) = mpsc::channel(4);
    tokio::task::spawn_local(async move {
        let window = window.clamp(1, MAX_STREAM_WINDOW_BYTES);
        loop {
            let mut req = client.pull_request();
            req.get().set_max_bytes(window);
            // A dropped reader cancels the pull in flight (and with it the
            // body), even when the guest never answers it.
            let answer = tokio::select! {
                answer = req.send().promise => answer,
                () = tx.closed() => return,
            };
            let chunk = match answer {
                Ok(reply) => match reply.get() {
                    Ok(r) => match r.get_result() {
                        Ok(result) => match result.which() {
                            Ok(pull_reply::Ok(ok)) => match ok {
                                Ok(ok) => match ok.get_chunk() {
                                    Ok(bytes) => {
                                        let done = ok.get_done() || bytes.is_empty();
                                        if bytes.is_empty() {
                                            ByteChunk::Eof
                                        } else {
                                            let data = bytes.to_vec();
                                            if done {
                                                if tx.send(ByteChunk::Data(data)).await.is_err() {
                                                    return;
                                                }
                                                ByteChunk::Eof
                                            } else {
                                                ByteChunk::Data(data)
                                            }
                                        }
                                    }
                                    Err(err) => ByteChunk::Err(std::io::Error::other(err)),
                                },
                                Err(err) => ByteChunk::Err(std::io::Error::other(err)),
                            },
                            Ok(pull_reply::Err(err)) => {
                                let pe = err
                                    .map(read_error)
                                    .unwrap_or_else(|e| PluginError::unavailable(e.to_string()));
                                ByteChunk::Err(std::io::Error::other(pe))
                            }
                            Err(err) => ByteChunk::Err(std::io::Error::other(err)),
                        },
                        Err(err) => ByteChunk::Err(std::io::Error::other(err)),
                    },
                    Err(err) => ByteChunk::Err(std::io::Error::other(err)),
                },
                Err(err) => ByteChunk::Err(std::io::Error::other(err)),
            };
            let eof = matches!(chunk, ByteChunk::Eof | ByteChunk::Err(_));
            if tx.send(chunk).await.is_err() {
                return;
            }
            if eof {
                return;
            }
        }
    });
    Box::pin(ByteSourceAsyncRead {
        rx,
        buf: Vec::new(),
        pos: 0,
        done: false,
    })
}

/// An adapter's `executeStreamed` answer, read ahead so a reply that fits
/// one scalar travels inline (see
/// [`crate::db_stream::ExecuteStream::settle_inline`]).
///
/// # Errors
///
/// Returns the adapter's own error unchanged; a read error while settling
/// stays inside the returned stream, replayed after the bytes read ahead.
async fn settle_inline_reply(
    outcome: Result<crate::db_stream::ExecuteStream>,
) -> Result<crate::db_stream::ExecuteStream> {
    match outcome {
        Ok(stream) => Ok(stream
            .settle_inline(usize::try_from(MAX_SCALAR_BYTES).unwrap_or(usize::MAX))
            .await),
        Err(err) => Err(err),
    }
}

/// Fills an `ExecuteStreamReply` from an adapter's answer: inline frames
/// travel as `inline`, a reader becomes a `ByteSource` pulled in windows.
fn write_execute_stream_reply(
    mut result: execute_stream_reply::Builder<'_>,
    outcome: Result<crate::db_stream::ExecuteStream>,
) {
    match outcome {
        Ok(stream) => match stream.into_body() {
            crate::db_stream::ExecuteStreamBody::Inline(bytes) => result.set_inline(&bytes),
            crate::db_stream::ExecuteStreamBody::Reader(reader) => {
                result.set_stream(byte_source_from_async_read(
                    reader,
                    crate::db_stream_pipe::DB_STREAM_WINDOW_BYTES,
                ));
            }
        },
        Err(err) => write_error(result.init_err(), &err),
    }
}

/// Reads an `ExecuteStreamReply` into an [`crate::db_stream::ExecuteStream`]
/// (`err` is returned as the adapter's error).
///
/// # Errors
///
/// Returns the adapter's error when the reply is its `err` member, or
/// [`PluginError`] when the union or its payload cannot be read.
fn read_execute_stream_reply(
    result: execute_stream_reply::Reader<'_>,
) -> Result<crate::db_stream::ExecuteStream> {
    match result.which().map_err(from_capnp)? {
        execute_stream_reply::Inline(bytes) => Ok(crate::db_stream::ExecuteStream::inline(
            bytes.map_err(from_capnp)?.to_vec(),
        )),
        execute_stream_reply::Stream(source) => Ok(crate::db_stream::ExecuteStream::reader(
            async_read_from_byte_source(
                source.map_err(from_capnp)?,
                crate::db_stream_pipe::DB_STREAM_WINDOW_BYTES,
            ),
        )),
        execute_stream_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
    }
}

/// Decode a [`ListPage`] and reject pages larger than `max`.
///
/// # Errors
///
/// Returns [`PluginError`] when the page exceeds `max` or a nested object
/// cannot be read.
pub(crate) fn decode_list_page(
    page: crate::plugin_capnp::list_page::Reader<'_>,
    max: u32,
) -> Result<ListPage> {
    let list = page.get_objects().map_err(from_capnp)?;
    if list.len() > max {
        return Err(PluginError::payload_too_large(format!(
            "list page of {} objects exceeds {max}",
            list.len()
        )));
    }
    let mut objects = Vec::with_capacity(list.len() as usize);
    for item in list.iter() {
        objects.push(crate::storage_ops::read_object_info(item)?);
    }
    let cursor = text_of(page.get_next_cursor().map_err(from_capnp)?);
    Ok(ListPage {
        objects,
        next_cursor: non_empty(cursor),
        signatures_included: page.get_signatures_included(),
        modified_since_applied: page.get_modified_since_applied(),
    })
}

/// Encodes a [`ListPage`].
///
/// # Errors
///
/// Returns `payload_too_large` when the object list cannot be encoded.
pub(crate) fn fill_list_page(
    mut out: crate::plugin_capnp::list_page::Builder<'_>,
    page: &ListPage,
) -> Result<()> {
    if let Some(c) = &page.next_cursor {
        out.set_next_cursor(c);
    }
    out.set_signatures_included(page.signatures_included);
    out.set_modified_since_applied(page.modified_since_applied);
    let mut list = out.init_objects(capnp_u32_len(page.objects.len(), "list page")?);
    for (i, obj) in page.objects.iter().enumerate() {
        crate::storage_ops::fill_object_info(
            list.reborrow().get(capnp_u32_len(i, "list page")?),
            obj,
        );
    }
    Ok(())
}

/// Cap'n Proto server wrapping a [`Destination`] trait object.
pub struct DestinationServer {
    inner: Arc<dyn Destination>,
    window: u32,
}

impl DestinationServer {
    /// Serves `inner` with the given stream window.
    #[must_use]
    pub fn new(inner: Arc<dyn Destination>, window: u32) -> Self {
        Self {
            inner,
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
        }
    }
}

/// Reads the exact object key and provider identity for a conditional deletion.
/// Both fields must be present as nonempty UTF-8. The delegate receives their
/// original contents, including quotes and other provider-specific syntax.
///
/// # Errors
///
/// Returns a plugin error if either field cannot be read or is empty.
pub fn read_delete_if_match(
    params: dest_iface::delete_if_match_params::Reader<'_>,
) -> Result<(String, String)> {
    let key = strict_text(params.get_key())?;
    let etag = strict_text(params.get_etag())?;
    if key.is_empty() || etag.is_empty() {
        return Err(PluginError::invalid_params(
            "deleteIfMatch requires a key and identity",
        ));
    }
    Ok((key, etag))
}

impl dest_iface::Server for DestinationServer {
    async fn head(
        self: Rc<Self>,
        params: dest_iface::HeadParams,
        mut results: dest_iface::HeadResults,
    ) -> capnp::Result<()> {
        let key = params.get()?.get_key()?.to_string().unwrap_or_default();
        let result = results.get().init_result();
        match self.inner.head(&key).await {
            Ok(Some(meta)) => {
                let mut ok = result.init_ok();
                ok.set_found(true);
                fill_metadata(ok.get_meta()?, &meta);
            }
            Ok(None) => {
                result.init_ok().set_found(false);
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn list(
        self: Rc<Self>,
        params: dest_iface::ListParams,
        mut results: dest_iface::ListResults,
    ) -> capnp::Result<()> {
        let options = {
            let o = params.get()?.get_options()?;
            ListOptions {
                prefix: o.get_prefix().ok().map(text_of).unwrap_or_default(),
                cursor: {
                    let c = o.get_cursor().ok().map(text_of).unwrap_or_default();
                    if c.is_empty() {
                        None
                    } else {
                        Some(c)
                    }
                },
                limit: o.get_limit(),
                with_signatures: o.get_with_signatures(),
                modified_since_ms: non_zero(o.get_modified_since_ms()),
            }
        };
        let result = results.get().init_result();
        match self.inner.list(options).await {
            Ok(page) => {
                if let Err(err) = fill_list_page(result.init_ok(), &page) {
                    return Err(capnp::Error::failed(err.to_string()));
                }
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn get(
        self: Rc<Self>,
        params: dest_iface::GetParams,
        mut results: dest_iface::GetResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let key = p.get_key().ok().map(text_of).unwrap_or_default();
        let range = p.get_options().ok().and_then(|o| {
            o.get_range().ok().map(|r| ByteRange {
                offset: r.get_offset(),
                length: {
                    let n = r.get_length();
                    if n == 0 {
                        None
                    } else {
                        Some(n)
                    }
                },
            })
        });
        let result = results.get().init_result();
        match self.inner.get(&key, range).await {
            Ok(read) => {
                let mut ok = result.init_ok();
                fill_metadata(ok.reborrow().get_meta()?, &read.meta);
                ok.set_body(byte_source_from_async_read(read.body, self.window));
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn put(
        self: Rc<Self>,
        params: dest_iface::PutParams,
        mut results: dest_iface::PutResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let key = p.get_key().ok().map(text_of).unwrap_or_default();
        let body = p.get_body().ok();
        let options = match p
            .get_options()
            .map_err(from_capnp)
            .and_then(read_write_options)
        {
            Ok(options) => options,
            Err(err) => {
                write_error(results.get().init_result().init_err(), &err);
                return Ok(());
            }
        };
        let result = results.get().init_result();
        let Some(body) = body else {
            write_error(
                result.init_err(),
                &PluginError::invalid_params("put missing body stream"),
            );
            return Ok(());
        };
        let reader = async_read_from_byte_source(body, self.window);
        match self.inner.put(&key, reader, options).await {
            Ok(put) => fill_put_result(result.init_ok(), &put),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn commit(
        self: Rc<Self>,
        params: dest_iface::CommitParams,
        mut results: dest_iface::CommitResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let key = p.get_key().ok().map(text_of).unwrap_or_default();
        let token = p.get_commit_token().ok().map(text_of).unwrap_or_default();
        let result = results.get().init_result();
        match self.inner.commit(&key, &token).await {
            Ok(put) => fill_put_result(result.init_ok(), &put),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn abort_stage(
        self: Rc<Self>,
        params: dest_iface::AbortStageParams,
        mut results: dest_iface::AbortStageResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let key = p.get_key().ok().map(text_of).unwrap_or_default();
        let token = p.get_commit_token().ok().map(text_of).unwrap_or_default();
        let mut result = results.get().init_result();
        match self.inner.abort_stage(&key, &token).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn copy(
        self: Rc<Self>,
        params: dest_iface::CopyParams,
        mut results: dest_iface::CopyResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let from = p.get_from().ok().map(text_of).unwrap_or_default();
        let to = p.get_to().ok().map(text_of).unwrap_or_default();
        let result = results.get().init_result();
        match self.inner.copy(&from, &to).await {
            Ok(copy) => result.init_ok().set_bytes_copied(copy.bytes_copied),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn delete(
        self: Rc<Self>,
        params: dest_iface::DeleteParams,
        mut results: dest_iface::DeleteResults,
    ) -> capnp::Result<()> {
        let key = params.get()?.get_key()?.to_string().unwrap_or_default();
        let mut result = results.get().init_result();
        match self.inner.delete(&key).await {
            Ok(()) => {
                result.set_ok(());
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn delete_if_match(
        self: Rc<Self>,
        params: dest_iface::DeleteIfMatchParams,
        mut results: dest_iface::DeleteIfMatchResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let mut result = results.get().init_result();
        let deleted = match read_delete_if_match(p) {
            Ok((key, etag)) => self.inner.delete_if_match(&key, &etag).await,
            Err(err) => Err(err),
        };
        match deleted {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn move_(
        self: Rc<Self>,
        params: dest_iface::MoveParams,
        mut results: dest_iface::MoveResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let decoded = (|| -> Result<_> {
            Ok((
                strict_text(p.get_from())?,
                strict_text(p.get_to())?,
                crate::storage_ops::read_move_options(p.get_options().map_err(from_capnp)?)?,
            ))
        })();
        let result = results.get().init_result();
        let outcome = match decoded {
            Ok((from, to, options)) => self.inner.move_object(&from, &to, options).await,
            Err(err) => Err(err),
        };
        match outcome {
            Ok(moved) => crate::storage_ops::fill_move_result(result.init_ok(), moved),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn move_many(
        self: Rc<Self>,
        params: dest_iface::MoveManyParams,
        mut results: dest_iface::MoveManyResults,
    ) -> capnp::Result<()> {
        let request = crate::storage_ops::read_move_many_request(params.get()?.get_request()?);
        let result = results.get().init_result();
        let outcome = match request {
            Ok(request) => self.inner.move_many(request).await,
            Err(err) => Err(err),
        };
        match outcome {
            Ok(page) => {
                if let Err(err) = crate::storage_ops::fill_move_many_page(result.init_ok(), &page) {
                    return Err(capnp::Error::failed(err.to_string()));
                }
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn delete_many(
        self: Rc<Self>,
        params: dest_iface::DeleteManyParams,
        mut results: dest_iface::DeleteManyResults,
    ) -> capnp::Result<()> {
        let keys = read_key_list("deleteMany", params.get()?.get_keys()?);
        let result = results.get().init_result();
        let outcome = match keys {
            Ok(keys) => self.inner.delete_many(keys).await,
            Err(err) => Err(err),
        };
        match outcome {
            Ok(outcomes) => {
                if let Err(err) =
                    crate::storage_ops::fill_delete_many_result(result.init_ok(), &outcomes)
                {
                    return Err(capnp::Error::failed(err.to_string()));
                }
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn head_many(
        self: Rc<Self>,
        params: dest_iface::HeadManyParams,
        mut results: dest_iface::HeadManyResults,
    ) -> capnp::Result<()> {
        let keys = read_key_list("headMany", params.get()?.get_keys()?);
        let result = results.get().init_result();
        let outcome = match keys {
            Ok(keys) => self.inner.head_many(keys).await,
            Err(err) => Err(err),
        };
        match outcome {
            Ok(objects) => {
                if let Err(err) =
                    crate::storage_ops::fill_head_many_result(result.init_ok(), &objects)
                {
                    return Err(capnp::Error::failed(err.to_string()));
                }
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn translate_keys(
        self: Rc<Self>,
        params: dest_iface::TranslateKeysParams,
        mut results: dest_iface::TranslateKeysResults,
    ) -> capnp::Result<()> {
        let keys = read_key_list("translateKeys", params.get()?.get_keys()?);
        let result = results.get().init_result();
        let outcome = match keys {
            Ok(keys) => self.inner.translate_keys(keys).await,
            Err(err) => Err(err),
        };
        match outcome {
            Ok(keys) => {
                if let Err(err) =
                    crate::storage_ops::fill_translate_keys_result(result.init_ok(), &keys)
                {
                    return Err(capnp::Error::failed(err.to_string()));
                }
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn changes(
        self: Rc<Self>,
        params: dest_iface::ChangesParams,
        mut results: dest_iface::ChangesResults,
    ) -> capnp::Result<()> {
        let request = crate::storage_ops::read_changes_request(params.get()?.get_request()?);
        let result = results.get().init_result();
        let outcome = match request {
            Ok(request) => self.inner.changes(request).await,
            Err(err) => Err(err),
        };
        match outcome {
            Ok(page) => {
                if let Err(err) = crate::storage_ops::fill_changes_page(result.init_ok(), &page) {
                    return Err(capnp::Error::failed(err.to_string()));
                }
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

/// Reads a batch call's key list, bounded by [`crate::MAX_BATCH_KEYS`].
///
/// # Errors
///
/// Returns `invalid_params` for an empty list, `payload_too_large` above the
/// cap, or [`PluginError`] when an entry cannot be read.
fn read_key_list(what: &str, list: capnp::text_list::Reader<'_>) -> Result<Vec<String>> {
    crate::storage_ops::require_batch_len(what, list.len() as usize)?;
    let mut keys = Vec::with_capacity(list.len() as usize);
    for key in list.iter() {
        keys.push(strict_text(key)?);
    }
    Ok(keys)
}

/// Writes a batch call's key list.
///
/// # Errors
///
/// Returns `payload_too_large` when the list cannot be encoded.
fn fill_key_list(builder: capnp::text_list::Builder<'_>, keys: &[String]) -> Result<()> {
    let mut list = builder;
    for (i, key) in keys.iter().enumerate() {
        list.set(capnp_u32_len(i, "key list")?, key);
    }
    Ok(())
}

/// Host-side [`Destination`] over a capnp destination stub.
#[derive(Clone)]
pub struct DestinationClient {
    client: dest_iface::Client,
    window: u32,
    max_list_page: u32,
}

impl DestinationClient {
    /// Wraps a capnp destination client.
    #[must_use]
    pub fn new(client: dest_iface::Client, window: u32) -> Self {
        Self {
            client,
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
            max_list_page: MAX_LIST_PAGE,
        }
    }

    /// Applies negotiated list-page cardinality.
    #[must_use]
    pub fn with_max_list_page(mut self, max_list_page: u32) -> Self {
        self.max_list_page = max_list_page.max(1);
        self
    }
}

#[async_trait::async_trait(?Send)]
impl Destination for DestinationClient {
    async fn head(&self, key: &str) -> Result<Option<ObjectMetadata>> {
        let mut req = self.client.head_request();
        req.get().set_key(key);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            head_reply::Ok(ok) => {
                let ok = ok.map_err(from_capnp)?;
                if !ok.get_found() {
                    return Ok(None);
                }
                Ok(Some(read_metadata(ok.get_meta().map_err(from_capnp)?)?))
            }
            head_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn list(&self, options: ListOptions) -> Result<ListPage> {
        let mut req = self.client.list_request();
        {
            let mut o = req.get().get_options().map_err(from_capnp)?;
            o.set_prefix(&options.prefix);
            if let Some(c) = &options.cursor {
                o.set_cursor(c);
            }
            o.set_limit(options.limit);
            o.set_with_signatures(options.with_signatures);
            o.set_modified_since_ms(options.modified_since_ms.unwrap_or(0));
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            list_reply::Ok(page) => decode_list_page(page.map_err(from_capnp)?, self.max_list_page),
            list_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn get(&self, key: &str, range: Option<ByteRange>) -> Result<ReadResult> {
        let mut req = self.client.get_request();
        req.get().set_key(key);
        if let Some(range) = range {
            let o = req.get().get_options().map_err(from_capnp)?;
            let mut r = o.get_range().map_err(from_capnp)?;
            r.set_offset(range.offset);
            r.set_length(range.length.unwrap_or(0));
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            get_reply::Ok(ok) => {
                let ok = ok.map_err(from_capnp)?;
                Ok(ReadResult {
                    meta: read_metadata(ok.get_meta().map_err(from_capnp)?)?,
                    body: async_read_from_byte_source(
                        ok.get_body().map_err(from_capnp)?,
                        self.window,
                    ),
                })
            }
            get_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn put(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> Result<PutResult> {
        let mut req = self.client.put_request();
        req.get().set_key(key);
        req.get()
            .set_body(byte_source_from_async_read(body, self.window));
        {
            let o = req.get().get_options().map_err(from_capnp)?;
            fill_write_options(o, &options);
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            put_reply::Ok(r) => read_put_result(r.map_err(from_capnp)?),
            put_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn copy(&self, from: &str, to: &str) -> Result<CopyResult> {
        let mut req = self.client.copy_request();
        req.get().set_from(from);
        req.get().set_to(to);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            copy_reply::Ok(r) => Ok(CopyResult {
                bytes_copied: r.map_err(from_capnp)?.get_bytes_copied(),
            }),
            copy_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn delete(&self, key: &str) -> Result<()> {
        let mut req = self.client.delete_request();
        req.get().set_key(key);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            empty_reply::Ok(()) => Ok(()),
            empty_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn delete_if_match(&self, key: &str, etag: &str) -> Result<()> {
        let mut req = self.client.delete_if_match_request();
        req.get().set_key(key);
        req.get().set_etag(etag);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            empty_reply::Ok(()) => Ok(()),
            empty_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn commit(&self, key: &str, commit_token: &str) -> Result<PutResult> {
        let mut req = self.client.commit_request();
        req.get().set_key(key);
        req.get().set_commit_token(commit_token);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            put_reply::Ok(r) => read_put_result(r.map_err(from_capnp)?),
            put_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn abort_stage(&self, key: &str, commit_token: &str) -> Result<()> {
        let mut req = self.client.abort_stage_request();
        req.get().set_key(key);
        req.get().set_commit_token(commit_token);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            empty_reply::Ok(()) => Ok(()),
            empty_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn move_object(
        &self,
        from: &str,
        to: &str,
        options: crate::MoveOptions,
    ) -> Result<crate::MoveResult> {
        let mut req = self.client.move_request();
        req.get().set_from(from);
        req.get().set_to(to);
        crate::storage_ops::fill_move_options(
            req.get().get_options().map_err(from_capnp)?,
            &options,
        );
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            crate::plugin_capnp::move_reply::Ok(r) => {
                Ok(crate::storage_ops::read_move_result(r.map_err(from_capnp)?))
            }
            crate::plugin_capnp::move_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn move_many(&self, request: crate::MoveManyRequest) -> Result<crate::MoveManyPage> {
        if let crate::MoveManyTarget::Pairs(pairs) = &request.target {
            crate::storage_ops::require_batch_len("moveMany", pairs.len())?;
        }
        let mut req = self.client.move_many_request();
        crate::storage_ops::fill_move_many_request(req.get().init_request(), &request)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        let page = match result.which().map_err(from_capnp)? {
            crate::plugin_capnp::move_many_reply::Ok(r) => {
                crate::storage_ops::read_move_many_page(r.map_err(from_capnp)?)?
            }
            crate::plugin_capnp::move_many_reply::Err(err) => {
                return Err(read_error(err.map_err(from_capnp)?))
            }
        };
        crate::storage_ops::validate_move_many_page(&request, &page)?;
        Ok(page)
    }

    async fn delete_many(&self, keys: Vec<String>) -> Result<Vec<crate::KeyOutcome>> {
        crate::storage_ops::require_batch_len("deleteMany", keys.len())?;
        let mut req = self.client.delete_many_request();
        fill_key_list(
            req.get().init_keys(capnp_u32_len(keys.len(), "key list")?),
            &keys,
        )?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        let outcomes = match result.which().map_err(from_capnp)? {
            crate::plugin_capnp::delete_many_reply::Ok(r) => {
                crate::storage_ops::read_delete_many_result(r.map_err(from_capnp)?)?
            }
            crate::plugin_capnp::delete_many_reply::Err(err) => {
                return Err(read_error(err.map_err(from_capnp)?))
            }
        };
        crate::storage_ops::validate_key_outcomes("deleteMany", &keys, &outcomes)?;
        Ok(outcomes)
    }

    async fn head_many(&self, keys: Vec<String>) -> Result<Vec<Option<ObjectMetadata>>> {
        crate::storage_ops::require_batch_len("headMany", keys.len())?;
        let mut req = self.client.head_many_request();
        fill_key_list(
            req.get().init_keys(capnp_u32_len(keys.len(), "key list")?),
            &keys,
        )?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        let objects = match result.which().map_err(from_capnp)? {
            crate::plugin_capnp::head_many_reply::Ok(r) => {
                crate::storage_ops::read_head_many_result(r.map_err(from_capnp)?)?
            }
            crate::plugin_capnp::head_many_reply::Err(err) => {
                return Err(read_error(err.map_err(from_capnp)?))
            }
        };
        crate::storage_ops::validate_head_many(&keys, &objects)?;
        Ok(objects)
    }

    async fn translate_keys(&self, keys: Vec<String>) -> Result<Vec<String>> {
        crate::storage_ops::require_batch_len("translateKeys", keys.len())?;
        let mut req = self.client.translate_keys_request();
        fill_key_list(
            req.get().init_keys(capnp_u32_len(keys.len(), "key list")?),
            &keys,
        )?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        let translated = match result.which().map_err(from_capnp)? {
            crate::plugin_capnp::translate_keys_reply::Ok(r) => {
                crate::storage_ops::read_translate_keys_result(r.map_err(from_capnp)?)?
            }
            crate::plugin_capnp::translate_keys_reply::Err(err) => {
                return Err(read_error(err.map_err(from_capnp)?))
            }
        };
        crate::storage_ops::validate_translated_keys(&keys, &translated)?;
        Ok(translated)
    }

    async fn changes(&self, request: crate::ChangesRequest) -> Result<crate::ChangesPage> {
        let mut req = self.client.changes_request();
        crate::storage_ops::fill_changes_request(req.get().init_request(), &request);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        let page = match result.which().map_err(from_capnp)? {
            crate::plugin_capnp::changes_reply::Ok(r) => {
                crate::storage_ops::read_changes_page(r.map_err(from_capnp)?)?
            }
            crate::plugin_capnp::changes_reply::Err(err) => {
                return Err(read_error(err.map_err(from_capnp)?))
            }
        };
        crate::storage_ops::validate_changes_page(request.cursor.as_deref(), &page)?;
        Ok(page)
    }
}

/// Cap'n Proto server wrapping a [`Source`].
pub struct SourceServer {
    inner: Arc<dyn Source>,
    window: u32,
}

impl SourceServer {
    /// Serves `inner`.
    #[must_use]
    pub fn new(inner: Arc<dyn Source>, window: u32) -> Self {
        Self {
            inner,
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
        }
    }
}

impl source_capnp::Server for SourceServer {
    async fn open(
        self: Rc<Self>,
        params: source_capnp::OpenParams,
        mut results: source_capnp::OpenResults,
    ) -> capnp::Result<()> {
        let key = params.get()?.get_key()?.to_string().unwrap_or_default();
        let result = results.get().init_result();
        match self.inner.open(&key).await {
            Ok(read) => {
                let mut ok = result.init_ok();
                fill_metadata(ok.reborrow().get_meta()?, &read.meta);
                ok.set_body(byte_source_from_async_read(read.body, self.window));
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

/// Host-side [`Source`] over a capnp source stub.
#[derive(Clone)]
pub struct SourceClient {
    client: source_capnp::Client,
    window: u32,
}

impl SourceClient {
    /// Wraps a capnp source client.
    #[must_use]
    pub fn new(client: source_capnp::Client, window: u32) -> Self {
        Self {
            client,
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl Source for SourceClient {
    async fn open(&self, key: &str) -> Result<ReadResult> {
        let mut req = self.client.open_request();
        req.get().set_key(key);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            open_reply::Ok(ok) => {
                let ok = ok.map_err(from_capnp)?;
                Ok(ReadResult {
                    meta: read_metadata(ok.get_meta().map_err(from_capnp)?)?,
                    body: async_read_from_byte_source(
                        ok.get_body().map_err(from_capnp)?,
                        self.window,
                    ),
                })
            }
            open_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }
}

struct ProgressServer {
    inner: Arc<dyn ProgressSink>,
}

impl progress_sink::Server for ProgressServer {
    async fn report(
        self: Rc<Self>,
        params: progress_sink::ReportParams,
        mut results: progress_sink::ReportResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let percent = p.get_percent();
        let message = p.get_message().ok().map(text_of).unwrap_or_default();
        let mut result = results.get().init_result();
        match self.inner.report(percent, &message).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

struct CancellationServer {
    inner: Arc<dyn Cancellation>,
}

impl cancellation::Server for CancellationServer {
    async fn poll(
        self: Rc<Self>,
        _params: cancellation::PollParams,
        mut results: cancellation::PollResults,
    ) -> capnp::Result<()> {
        match self.inner.poll().await {
            Ok(cancelled) => {
                results.get().set_cancelled(cancelled);
                Ok(())
            }
            Err(err) => Err(capnp::Error::failed(format!("cancellation poll: {err}"))),
        }
    }
}

struct CancellationClient {
    client: cancellation::Client,
}

#[async_trait::async_trait(?Send)]
impl Cancellation for CancellationClient {
    async fn poll(&self) -> Result<bool> {
        let req = self.client.poll_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        Ok(reply.get().map_err(from_capnp)?.get_cancelled())
    }
}

/// Cap'n Proto server wrapping [`PluginWorker`].
pub struct PluginServer {
    inner: Arc<dyn PluginWorker>,
    window: u32,
}

impl PluginServer {
    /// Serves `inner`.
    #[must_use]
    pub fn new(inner: Arc<dyn PluginWorker>, window: u32) -> Self {
        Self {
            inner,
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
        }
    }
}

impl plugin_worker::Server for PluginServer {
    async fn describe(
        self: Rc<Self>,
        _params: plugin_worker::DescribeParams,
        mut results: plugin_worker::DescribeResults,
    ) -> capnp::Result<()> {
        let result = results.get().init_result();
        match self.inner.describe().await {
            Ok(d) => fill_describe(result.init_ok(), &d)?,
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn open(
        self: Rc<Self>,
        params: plugin_worker::OpenParams,
        mut results: plugin_worker::OpenResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let invocation = read_invocation(p.get_invocation()?)?;
        let bindings = read_bindings(p.get_bindings()?, self.window)?;
        let result = results.get().init_result();
        match self.inner.open(invocation, bindings).await {
            Ok(eps) => fill_entrypoints(result.init_ok(), eps, self.window),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn shutdown(
        self: Rc<Self>,
        _params: plugin_worker::ShutdownParams,
        mut results: plugin_worker::ShutdownResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.shutdown().await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn database_migrations(
        self: Rc<Self>,
        params: plugin_worker::DatabaseMigrationsParams,
        mut results: plugin_worker::DatabaseMigrationsResults,
    ) -> capnp::Result<()> {
        let binding = params
            .get()?
            .get_binding()
            .ok()
            .map(text_of)
            .unwrap_or_default();
        let result = results.get().init_result();
        match self.inner.database_migrations(&binding).await {
            Ok(migrations) => match require_plugin_migration_registration(&migrations) {
                Ok(()) => {
                    if let Err(err) = fill_plugin_migrations(result.init_ok(), &migrations) {
                        return Err(capnp::Error::failed(err.to_string()));
                    }
                }
                Err(err) => write_error(result.init_err(), &err),
            },
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

/// Decode host-granted [`Bindings`] on the guest side of `open`.
///
/// Null capability pointers become `None` / [`NeverCancel`].
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested struct or list cannot be read.
fn read_bindings(b: bindings::Reader<'_>, window: u32) -> capnp::Result<Bindings> {
    let config = read_extensible_config(b.get_config()?);
    let secrets = read_extensible_config(b.get_secrets()?);
    let adapter = read_database_adapter_config(b.get_adapter()?)?;
    let events: Option<Box<dyn EventPublisher>> = if b.has_events() {
        Some(Box::new(EventPublisherClient {
            client: b.get_events()?,
        }))
    } else {
        None
    };
    let mut databases: Vec<(String, Box<dyn GuestDatabase>)> = Vec::new();
    if b.has_databases() {
        for entry in b.get_databases()?.iter() {
            let name = entry.get_name()?.to_str()?.to_string();
            let client = entry.get_database()?;
            databases.push((name, Box::new(GuestDatabaseClient { client })));
        }
    }
    let cancel: Box<dyn Cancellation> = if b.has_cancel() {
        Box::new(CancellationClient {
            client: b.get_cancel()?,
        })
    } else {
        Box::new(NeverCancel)
    };
    let storage: Option<Box<dyn Destination>> = if b.has_storage() {
        Some(Box::new(DestinationClient::new(b.get_storage()?, window)))
    } else {
        None
    };
    let mut queues: Vec<NamedQueueBinding> = Vec::new();
    if b.has_queues() {
        for entry in b.get_queues()?.iter() {
            queues.push(NamedQueueBinding {
                name: entry.get_name()?.to_str()?.to_string(),
                queue: entry.get_queue()?.to_str()?.to_string(),
                producer: Box::new(QueueProducerClient {
                    client: entry.get_producer()?,
                }),
            });
        }
    }
    let mut kv: Vec<NamedKvBinding> = Vec::new();
    if b.has_kv() {
        for entry in b.get_kv()?.iter() {
            kv.push(NamedKvBinding {
                name: entry.get_name()?.to_str()?.to_string(),
                namespace: entry.get_namespace()?.to_str()?.to_string(),
                kv: Box::new(KvNamespaceClient {
                    client: entry.get_kv()?,
                }),
            });
        }
    }
    let mut buckets: Vec<crate::NamedBucketBinding> = Vec::new();
    if b.has_buckets() {
        for entry in b.get_buckets()?.iter() {
            buckets.push(crate::NamedBucketBinding {
                name: entry.get_name()?.to_str()?.to_string(),
                bucket: Box::new(DestinationClient::new(entry.get_bucket()?, window)),
            });
        }
    }
    let mut metrics_datasets: Vec<crate::NamedMetricsDatasetBinding> = Vec::new();
    if b.has_metrics_datasets() {
        for entry in b.get_metrics_datasets()?.iter() {
            metrics_datasets.push(crate::NamedMetricsDatasetBinding {
                name: entry.get_name()?.to_str()?.to_string(),
                dataset: Box::new(MetricsDatasetClient::new(entry.get_dataset()?)),
            });
        }
    }
    let sockets: Option<Box<dyn crate::Sockets>> = if b.has_sockets() {
        Some(Box::new(SocketsClient::new(b.get_sockets()?)))
    } else {
        None
    };
    let webhooks: Option<Box<dyn crate::Webhooks>> = if b.has_webhooks() {
        Some(Box::new(WebhooksClient::new(b.get_webhooks()?)))
    } else {
        None
    };
    let network = if b.has_network() {
        read_network_grant(b.get_network()?)?
    } else {
        crate::NetworkGrant::default()
    };
    let host_env = if b.has_host_env() {
        read_host_values(b.get_host_env()?, crate::bound_host_env)?
    } else {
        crate::HostValues::new()
    };
    let host_files = if b.has_host_files() {
        read_host_values(b.get_host_files()?, crate::bound_host_files)?
    } else {
        crate::HostValues::new()
    };
    let mut scopes = Vec::new();
    if b.has_scopes() {
        for scope in b.get_scopes()?.iter() {
            scopes.push(scope?.to_str()?.to_string());
        }
    }
    let notify: Option<Box<dyn NotificationRaiser>> = if b.has_notify() {
        Some(Box::new(NotificationRaiserClient::new(b.get_notify()?)))
    } else {
        None
    };
    let origin: Option<Box<dyn crate::Origin>> = if b.has_origin() {
        Some(Box::new(origin_glue::OriginClient::new(
            b.get_origin()?,
            MAX_STREAM_WINDOW_BYTES,
        )))
    } else {
        None
    };
    let ai: Option<Box<dyn AiRunner>> = if b.has_ai() {
        Some(Box::new(AiRunnerClient::new(b.get_ai()?)))
    } else {
        None
    };
    let activity: Option<Box<dyn crate::Activity>> = if b.has_activity() {
        Some(Box::new(ActivityClient::new(b.get_activity()?)))
    } else {
        None
    };
    let patrons: Option<Box<dyn crate::Patrons>> = if b.has_patrons() {
        Some(Box::new(PatronsClient::new(b.get_patrons()?)))
    } else {
        None
    };
    let library: Option<Box<dyn crate::Library>> = if b.has_library() {
        Some(Box::new(LibraryClient::new(b.get_library()?)))
    } else {
        None
    };
    let discover: Option<Box<dyn crate::Discover>> = if b.has_discover() {
        Some(Box::new(DiscoverClient::new(b.get_discover()?)))
    } else {
        None
    };
    Ok(Bindings {
        config,
        secrets,
        adapter,
        network,
        host_env,
        host_files,
        scopes,
        events,
        databases,
        cancel,
        storage,
        queues,
        kv,
        buckets,
        metrics_datasets,
        sockets,
        webhooks,
        notify,
        origin,
        ai,
        activity,
        patrons,
        library,
        discover,
    })
}

/// Serve every exported entrypoint of `eps` as a capability on `b`.
fn fill_entrypoints(mut b: entrypoints::Builder<'_>, eps: Entrypoints, window: u32) {
    if let Some(x) = eps.event_consumer {
        b.set_event_consumer(capnp_rpc::new_client(EventConsumerServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.job_runner {
        b.set_job_runner(capnp_rpc::new_client(JobRunnerServer::new(
            Arc::from(x),
            window,
        )));
    }
    if let Some(x) = eps.storefront {
        b.set_storefront(capnp_rpc::new_client(ContentSourceServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.storage {
        b.set_storage(capnp_rpc::new_client(DestinationServer::new(
            Arc::from(x),
            window,
        )));
    }
    if let Some(x) = eps.database_adapter {
        b.set_database_adapter(capnp_rpc::new_client(DatabaseServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.remote_library {
        b.set_remote_library(capnp_rpc::new_client(RemoteLibraryServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.cli {
        b.set_cli(capnp_rpc::new_client(PluginCliServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.oidc {
        b.set_oidc(capnp_rpc::new_client(OidcServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.queue_consumer {
        b.set_queue_consumer(capnp_rpc::new_client(QueueConsumerServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.scheduled_handler {
        b.set_scheduled_handler(capnp_rpc::new_client(ScheduledHandlerServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.metadata {
        b.set_metadata(capnp_rpc::new_client(MetadataProviderServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.media_download {
        b.set_media_download(capnp_rpc::new_client(MediaDownloaderServer {
            inner: Arc::from(x),
            window,
        }));
    }
    if let Some(x) = eps.socket_handler {
        b.set_socket_handler(capnp_rpc::new_client(sockets_glue::SocketHandlerServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.webhook_handler {
        b.set_webhook_handler(capnp_rpc::new_client(webhooks_glue::WebhookHandlerServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.metadata_files {
        b.set_metadata_files(capnp_rpc::new_client(MetadataFilesServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.notifier {
        b.set_notifier(capnp_rpc::new_client(NotifierServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.ingress {
        b.set_ingress(capnp_rpc::new_client(origin_glue::IngressServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.ai {
        b.set_ai(capnp_rpc::new_client(AiModelsServer {
            inner: Arc::from(x),
        }));
    }
    if let Some(x) = eps.provisioning {
        b.set_provisioning(capnp_rpc::new_client(
            provisioning_glue::ProvisioningServer {
                inner: Arc::from(x),
            },
        ));
    }
    if let Some(x) = eps.observability_destination {
        b.set_observability_destination(capnp_rpc::new_client(
            observability_glue::ObservabilityDestinationServer {
                inner: Arc::from(x),
            },
        ));
    }
}

/// Encode plugin OIDC client templates into a Cap'n Proto `oidcClients` ok payload.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the `clients` list cannot be initialized.
fn fill_oidc_clients(
    mut ok: crate::plugin_capnp::oidc_clients_ok::Builder<'_>,
    clients: &[OidcClientTemplate],
) -> capnp::Result<()> {
    let mut list = ok.reborrow().init_clients(clients.len() as u32);
    for (i, tmpl) in clients.iter().enumerate() {
        fill_oidc_client_template(list.reborrow().get(i as u32), tmpl);
    }
    Ok(())
}

/// Encode one [`OidcClientTemplate`] onto a Cap'n Proto builder.
fn fill_oidc_client_template(mut b: oidc_client_template::Builder<'_>, tmpl: &OidcClientTemplate) {
    b.set_client_id(&tmpl.client_id);
    b.set_display_name(&tmpl.display_name);
    b.set_callback_path(&tmpl.callback_path);
    b.set_public_client(tmpl.public_client);
    {
        let mut scopes = b
            .reborrow()
            .init_default_scopes(tmpl.default_scopes.len() as u32);
        for (i, scope) in tmpl.default_scopes.iter().enumerate() {
            scopes.set(i as u32, scope);
        }
    }
    b.set_issue_refresh_token(tmpl.issue_refresh_token);
    b.set_origin_config_key(&tmpl.origin_config_key);
}

/// Decode one OIDC client template from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when a text or list field cannot be read.
fn read_oidc_client_template(r: oidc_client_template::Reader<'_>) -> Result<OidcClientTemplate> {
    let scopes = r.get_default_scopes().map_err(from_capnp)?;
    let mut default_scopes = Vec::new();
    for scope in scopes.iter() {
        default_scopes.push(scope.map_err(from_capnp)?.to_string().unwrap_or_default());
    }
    Ok(OidcClientTemplate {
        client_id: text_of(r.get_client_id().map_err(from_capnp)?),
        display_name: text_of(r.get_display_name().map_err(from_capnp)?),
        callback_path: text_of(r.get_callback_path().map_err(from_capnp)?),
        public_client: r.get_public_client(),
        default_scopes,
        issue_refresh_token: r.get_issue_refresh_token(),
        origin_config_key: text_of(r.get_origin_config_key().map_err(from_capnp)?),
    })
}

/// Encode plugin-owned migrations into a Cap'n Proto `databaseMigrations` ok payload.
///
/// Callers must already have passed [`require_plugin_migration_registration`].
/// List lengths use checked `u32` conversion.
///
/// # Errors
///
/// Returns [`PluginError::payload_too_large`] when a list length cannot fit in
/// Cap'n Proto `UInt32`.
fn fill_plugin_migrations(
    mut ok: plugin_migrations_ok::Builder<'_>,
    migrations: &[PluginMigration],
) -> Result<()> {
    let n = capnp_u32_len(migrations.len(), "plugin migrations")?;
    let mut list = ok.reborrow().init_migrations(n);
    for (i, migration) in migrations.iter().enumerate() {
        let idx = capnp_u32_len(i, "plugin migration index")?;
        fill_plugin_migration(list.reborrow().get(idx), migration)?;
    }
    Ok(())
}

/// Encode one [`PluginMigration`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns [`PluginError::payload_too_large`] when the operations list length
/// cannot fit in Cap'n Proto `UInt32`.
fn fill_plugin_migration(
    mut b: plugin_migration::Builder<'_>,
    migration: &PluginMigration,
) -> Result<()> {
    b.set_id(&migration.id);
    let n = capnp_u32_len(migration.operations.len(), "plugin migration operations")?;
    let mut ops = b.reborrow().init_operations(n);
    for (i, op) in migration.operations.iter().enumerate() {
        let idx = capnp_u32_len(i, "plugin migration operation index")?;
        let mut slot = ops.reborrow().get(idx);
        match op {
            PluginMigrationOp::Schema(sql) => slot.set_schema(sql),
            PluginMigrationOp::Data(sql) => slot.set_data(sql),
        }
    }
    Ok(())
}

/// Decode plugin-owned migrations from a Cap'n Proto `databaseMigrations` ok payload.
///
/// Rejects oversize lists and SQL text before allocating the corresponding
/// `String` / completing the `Vec`.
///
/// # Errors
///
/// Returns [`PluginError::payload_too_large`] when a list, SQL text, or the
/// aggregate registration exceeds the ABI limits.
fn read_plugin_migrations(r: plugin_migrations_ok::Reader<'_>) -> Result<Vec<PluginMigration>> {
    let list = r.get_migrations().map_err(from_capnp)?;
    if list.len() > MAX_LIST_PAGE {
        return Err(PluginError::payload_too_large(format!(
            "plugin migration count {} exceeds maxListPage ({MAX_LIST_PAGE})",
            list.len()
        )));
    }
    let cap = usize::try_from(list.len()).unwrap_or(0);
    let mut out = Vec::with_capacity(cap);
    let mut total = 0usize;
    let mut total_ops = 0usize;
    let max_reg = usize::try_from(MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES).unwrap_or(0);
    for item in list.iter() {
        out.push(read_plugin_migration(
            item,
            &mut total,
            &mut total_ops,
            max_reg,
        )?);
    }
    require_plugin_migration_registration(&out)?;
    Ok(out)
}

/// Decode one plugin-owned migration from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when the id or `operations` list cannot be read, or
/// a size limit is exceeded.
fn read_plugin_migration(
    r: plugin_migration::Reader<'_>,
    total: &mut usize,
    total_ops: &mut usize,
    max_reg: usize,
) -> Result<PluginMigration> {
    let id_text = r.get_id().map_err(from_capnp)?;
    let id_len = id_text.as_bytes().len();
    if id_len > MAX_PLUGIN_MIGRATION_ID_BYTES {
        return Err(PluginError::payload_too_large(format!(
            "plugin migration id is {id_len} bytes; maximum is {MAX_PLUGIN_MIGRATION_ID_BYTES}"
        )));
    }
    *total = total.saturating_add(id_len);
    if *total > max_reg {
        return Err(PluginError::payload_too_large(format!(
            "plugin migration registration is {total} bytes; exceeds \
             maxPluginMigrationRegistrationBytes ({max_reg})"
        )));
    }
    let id = text_of(id_text);
    let ops = r.get_operations().map_err(from_capnp)?;
    if ops.len() > MAX_PLUGIN_MIGRATION_OPS {
        return Err(PluginError::payload_too_large(format!(
            "plugin migration `{id}` has {} operations; exceeds maxPluginMigrationOps ({MAX_PLUGIN_MIGRATION_OPS})",
            ops.len()
        )));
    }
    let n_ops = usize::try_from(ops.len()).unwrap_or(0);
    *total_ops = total_ops.saturating_add(n_ops);
    if *total_ops > usize::try_from(MAX_PLUGIN_MIGRATION_TOTAL_OPS).unwrap_or(0) {
        return Err(PluginError::payload_too_large(format!(
            "plugin migration registration has {total_ops} operations; exceeds \
             maxPluginMigrationTotalOps ({MAX_PLUGIN_MIGRATION_TOTAL_OPS})"
        )));
    }
    let mut operations = Vec::with_capacity(n_ops);
    let max_sql = usize::try_from(MAX_SCALAR_BYTES).unwrap_or(0);
    for op in ops.iter() {
        operations.push(read_plugin_migration_op(op, &id, total, max_sql, max_reg)?);
    }
    Ok(PluginMigration { id, operations })
}

/// Decode one already-separated plugin migration operation from a Cap'n Proto reader.
///
/// # Errors
///
/// Returns [`PluginError`] when the operation union or SQL text cannot be read,
/// or the SQL / aggregate size limit is exceeded.
fn read_plugin_migration_op(
    r: plugin_migration_op::Reader<'_>,
    id: &str,
    total: &mut usize,
    max_sql: usize,
    max_reg: usize,
) -> Result<PluginMigrationOp> {
    let (is_schema, sql_text) = match r.which().map_err(from_capnp)? {
        plugin_migration_op::Schema(sql) => (true, sql.map_err(from_capnp)?),
        plugin_migration_op::Data(sql) => (false, sql.map_err(from_capnp)?),
    };
    let n = sql_text.as_bytes().len();
    if n > max_sql {
        return Err(PluginError::payload_too_large(format!(
            "plugin migration `{id}` SQL is {n} bytes; exceeds maxScalarBytes ({max_sql})"
        )));
    }
    *total = total.saturating_add(n);
    if *total > max_reg {
        return Err(PluginError::payload_too_large(format!(
            "plugin migration registration is {total} bytes; exceeds \
             maxPluginMigrationRegistrationBytes ({max_reg})"
        )));
    }
    let sql = text_of(sql_text);
    if is_schema {
        Ok(PluginMigrationOp::Schema(sql))
    } else {
        Ok(PluginMigrationOp::Data(sql))
    }
}

fn write_health_reply(result: health_reply::Builder<'_>, outcome: Result<HealthOk>) {
    match outcome {
        Ok(h) => {
            let mut ok = result.init_ok();
            ok.set_ok(h.ok);
            ok.set_detail(&h.detail);
        }
        Err(err) => write_error(result.init_err(), &err),
    }
}

fn write_event_result(b: event_result_capnp::Builder<'_>, result: &EventResult) {
    match result {
        EventResult::Ack => {
            b.init_ack();
        }
        EventResult::Retry {
            retry_at_unix_ms,
            reason,
        } => {
            let mut r = b.init_retry();
            r.set_retry_at_unix_ms(*retry_at_unix_ms);
            r.set_reason(reason);
        }
        EventResult::Reject { reason } => {
            b.init_reject().set_reason(reason);
        }
        EventResult::DeadLetter { reason } => {
            b.init_dead_letter().set_reason(reason);
        }
        EventResult::Suspended {
            checkpoint_json,
            checkpoint_schema_version,
            wake_at_unix_ms,
            wake_on_event_type,
            wake_on_filter_json,
        } => {
            let mut s = b.init_suspended();
            s.set_checkpoint_json(checkpoint_json);
            s.set_checkpoint_schema_version(*checkpoint_schema_version);
            s.set_wake_at_unix_ms(*wake_at_unix_ms);
            s.set_wake_on_event_type(wake_on_event_type);
            s.set_wake_on_filter_json(wake_on_filter_json);
        }
    }
}

/// Decode a [`DomainEvent`] from Cap'n Proto.
///
/// # Errors
///
/// Returns when a text or data field cannot be read from the message.
fn read_domain_event(r: domain_event::Reader<'_>) -> Result<DomainEvent> {
    let payload = r.get_payload().map_err(from_capnp)?.to_vec();
    if payload.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "domain event payload of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
            payload.len()
        )));
    }
    let checkpoint_json = text_of(r.get_checkpoint_json().map_err(from_capnp)?);
    if checkpoint_json.len() > MAX_CHECKPOINT_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "checkpoint of {} bytes exceeds {MAX_CHECKPOINT_BYTES}",
            checkpoint_json.len()
        )));
    }
    Ok(DomainEvent {
        event_id: text_of(r.get_event_id().map_err(from_capnp)?),
        event_type: text_of(r.get_event_type().map_err(from_capnp)?),
        schema_version: r.get_schema_version(),
        occurred_at_unix_ms: r.get_occurred_at_unix_ms(),
        account_id: text_of(r.get_account_id().map_err(from_capnp)?),
        correlation_id: text_of(r.get_correlation_id().map_err(from_capnp)?),
        causation_id: text_of(r.get_causation_id().map_err(from_capnp)?),
        deduplication_key: text_of(r.get_deduplication_key().map_err(from_capnp)?),
        delivery_attempt: r.get_delivery_attempt(),
        payload,
        checkpoint_json,
        checkpoint_schema_version: r.get_checkpoint_schema_version(),
        invocation_sequence: r.get_invocation_sequence(),
        resume_pending: r.get_resume_pending(),
        source: text_of(r.get_source().map_err(from_capnp)?),
    })
}

/// Encode a [`DomainEvent`] onto a Cap'n Proto builder.
fn write_domain_event(mut e: domain_event::Builder<'_>, event: &DomainEvent) {
    e.set_event_id(&event.event_id);
    e.set_event_type(&event.event_type);
    e.set_schema_version(event.schema_version);
    e.set_occurred_at_unix_ms(event.occurred_at_unix_ms);
    e.set_account_id(&event.account_id);
    e.set_correlation_id(&event.correlation_id);
    e.set_causation_id(&event.causation_id);
    e.set_deduplication_key(&event.deduplication_key);
    e.set_delivery_attempt(event.delivery_attempt);
    e.set_payload(&event.payload);
    e.set_checkpoint_json(&event.checkpoint_json);
    e.set_checkpoint_schema_version(event.checkpoint_schema_version);
    e.set_invocation_sequence(event.invocation_sequence);
    e.set_resume_pending(event.resume_pending);
    e.set_source(&event.source);
}

/// Reads a `List(Text)` of at most `maxListPage` entries.
///
/// # Errors
///
/// Returns `payload_too_large` when the list is longer than `maxListPage`,
/// or the Cap'n Proto error when a text cannot be read.
fn read_bounded_texts(list: capnp::text_list::Reader<'_>, what: &str) -> Result<Vec<String>> {
    if list.len() > MAX_LIST_PAGE {
        return Err(PluginError::payload_too_large(format!(
            "{what} of {} entries exceeds {MAX_LIST_PAGE}",
            list.len()
        )));
    }
    list.iter()
        .map(|text| text.map(text_of).map_err(from_capnp))
        .collect()
}

/// Rejects a cursor text longer than `maxEventCursorBytes`.
///
/// # Errors
///
/// Returns `invalid_cursor` when `cursor` is too long.
fn bounded_event_cursor(cursor: String) -> Result<String> {
    if cursor.len() > MAX_EVENT_CURSOR_BYTES as usize {
        return Err(PluginError::invalid_cursor(format!(
            "event cursor of {} bytes exceeds {MAX_EVENT_CURSOR_BYTES}",
            cursor.len()
        )));
    }
    Ok(cursor)
}

/// Decodes an [`EventReadRequest`] from Cap'n Proto.
///
/// # Errors
///
/// Returns when a field cannot be read, the cursor exceeds
/// `maxEventCursorBytes`, or the type list exceeds `maxListPage`.
pub(crate) fn read_event_read_request(
    r: event_read_request::Reader<'_>,
) -> Result<EventReadRequest> {
    Ok(EventReadRequest {
        after: bounded_event_cursor(text_of(r.get_after().map_err(from_capnp)?))?,
        since_unix_ms: r.get_since_unix_ms(),
        types: read_bounded_texts(r.get_types().map_err(from_capnp)?, "event types")?,
        limit: r.get_limit(),
    })
}

/// Encodes an [`EventReadRequest`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns when the type list is longer than a Cap'n Proto list can hold.
pub(crate) fn write_event_read_request(
    mut b: event_read_request::Builder<'_>,
    request: &EventReadRequest,
) -> capnp::Result<()> {
    b.set_after(&request.after);
    b.set_since_unix_ms(request.since_unix_ms);
    b.set_limit(request.limit);
    let mut types = b.init_types(u32_len(request.types.len())?);
    for (i, event_type) in request.types.iter().enumerate() {
        types.set(u32_len(i)?, event_type);
    }
    Ok(())
}

/// Decodes an [`EventReadPage`] from Cap'n Proto.
///
/// # Errors
///
/// Returns when a field cannot be read, an event breaks its own bounds, the
/// cursor exceeds `maxEventCursorBytes`, or a list exceeds `maxListPage`.
pub(crate) fn read_event_read_page(r: event_read_page::Reader<'_>) -> Result<EventReadPage> {
    let list = r.get_events().map_err(from_capnp)?;
    if list.len() > MAX_LIST_PAGE {
        return Err(PluginError::payload_too_large(format!(
            "event page of {} exceeds {MAX_LIST_PAGE}",
            list.len()
        )));
    }
    let events = list
        .iter()
        .map(read_domain_event)
        .collect::<Result<Vec<_>>>()?;
    Ok(EventReadPage {
        events,
        cursor: bounded_event_cursor(text_of(r.get_cursor().map_err(from_capnp)?))?,
        more: r.get_more(),
        expired_event_ids: read_bounded_texts(
            r.get_expired_event_ids().map_err(from_capnp)?,
            "expired event ids",
        )?,
        truncated: r.get_truncated(),
    })
}

/// Encodes an [`EventReadPage`] onto a Cap'n Proto builder.
///
/// # Errors
///
/// Returns when a list is longer than a Cap'n Proto list can hold.
pub(crate) fn write_event_read_page(
    mut b: event_read_page::Builder<'_>,
    page: &EventReadPage,
) -> capnp::Result<()> {
    b.set_cursor(&page.cursor);
    b.set_more(page.more);
    b.set_truncated(page.truncated);
    {
        let mut events = b.reborrow().init_events(u32_len(page.events.len())?);
        for (i, event) in page.events.iter().enumerate() {
            write_domain_event(events.reborrow().get(u32_len(i)?), event);
        }
    }
    let mut ids = b.init_expired_event_ids(u32_len(page.expired_event_ids.len())?);
    for (i, id) in page.expired_event_ids.iter().enumerate() {
        ids.set(u32_len(i)?, id);
    }
    Ok(())
}

/// Encodes an `EventPublisher.read` outcome onto its reply union.
///
/// # Errors
///
/// Returns when the page cannot be encoded.
fn write_event_read_reply(
    b: event_read_reply::Builder<'_>,
    outcome: &Result<EventReadPage>,
) -> capnp::Result<()> {
    match outcome {
        Ok(page) => write_event_read_page(b.init_ok(), page),
        Err(err) => {
            write_error(b.init_err(), err);
            Ok(())
        }
    }
}

/// Decodes an `EventPublisher.read` reply union.
///
/// # Errors
///
/// Returns the guest-visible error the reply carried, or the decode error.
fn read_event_read_reply(r: event_read_reply::Reader<'_>) -> Result<EventReadPage> {
    match r.which().map_err(from_capnp)? {
        event_read_reply::Ok(page) => read_event_read_page(page.map_err(from_capnp)?),
        event_read_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
    }
}

/// Which `EVENTS.read` Cap'n Proto struct [`roundtrip_event_read_message`]
/// decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventReadCodec {
    /// `EventReadRequest`, which the host decodes from a guest.
    Request,
    /// `EventReadPage`, which a guest decodes from the host.
    Page,
}

/// A value [`roundtrip_event_read_message`] decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventReadMessage {
    /// A decoded `EventReadRequest`.
    Request(EventReadRequest),
    /// A decoded `EventReadPage`.
    Page(EventReadPage),
}

/// Decodes one unpacked single-segment `EventReadRequest` or
/// `EventReadPage` message with the codec the RPC server and client use,
/// then checks `read(write(v)) == v`. The fuzz target and its replay test
/// drive this, so they reach the same bounds checks a peer's bytes do.
///
/// # Arguments
///
/// * `codec` - Which struct the message holds.
/// * `bytes` - The message, as `capnp::serialize` writes it.
///
/// # Returns
///
/// The decoded value, for the caller to check against its own bounds.
///
/// # Errors
///
/// [`RoundTripFailure::Rejected`] when the bytes do not decode or break a
/// bound; [`RoundTripFailure::Codec`] when a decoded value does not survive
/// `write` then `read` intact.
pub fn roundtrip_event_read_message(
    codec: EventReadCodec,
    bytes: &[u8],
) -> std::result::Result<EventReadMessage, RoundTripFailure> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    let rejected =
        |err: PluginError| RoundTripFailure::Rejected(capnp::Error::failed(err.to_string()));
    let codec_failure = |what: &str, err: &dyn std::fmt::Display| {
        RoundTripFailure::Codec(format!("{what} failed: {err}"))
    };
    let mut message = capnp::message::Builder::new_default();
    match codec {
        EventReadCodec::Request => {
            let first = read_event_read_request(reader.get_root()?).map_err(rejected)?;
            write_event_read_request(message.init_root(), &first)
                .map_err(|err| codec_failure("re-encode", &err))?;
            let again = read_event_read_request(
                message
                    .get_root_as_reader()
                    .map_err(|err| codec_failure("re-read", &err))?,
            )
            .map_err(|err| codec_failure("re-decode", &err))?;
            if first != again {
                return Err(RoundTripFailure::Codec(
                    "round trip changed the decoded EventReadRequest".to_string(),
                ));
            }
            Ok(EventReadMessage::Request(first))
        }
        EventReadCodec::Page => {
            let first = read_event_read_page(reader.get_root()?).map_err(rejected)?;
            write_event_read_page(message.init_root(), &first)
                .map_err(|err| codec_failure("re-encode", &err))?;
            let again = read_event_read_page(
                message
                    .get_root_as_reader()
                    .map_err(|err| codec_failure("re-read", &err))?,
            )
            .map_err(|err| codec_failure("re-decode", &err))?;
            if first != again {
                return Err(RoundTripFailure::Codec(
                    "round trip changed the decoded EventReadPage".to_string(),
                ));
            }
            Ok(EventReadMessage::Page(first))
        }
    }
}

struct ContentSourceServer {
    inner: Arc<dyn ContentSource>,
}

impl content_source_capnp::Server for ContentSourceServer {
    async fn login(
        self: Rc<Self>,
        params: content_source_capnp::LoginParams,
        mut results: content_source_capnp::LoginResults,
    ) -> capnp::Result<()> {
        let params = read_login_params(params.get()?.get_params()?)?;
        let outcome = self.inner.login(params).await;
        write_login_reply(results.get().init_result(), &outcome)
    }

    async fn scan(
        self: Rc<Self>,
        params: content_source_capnp::ScanParams,
        mut results: content_source_capnp::ScanResults,
    ) -> capnp::Result<()> {
        let params = read_scan_params(params.get()?.get_params()?)?;
        let outcome = self.inner.scan(params).await;
        write_scan_reply(results.get().init_result(), &outcome)
    }

    async fn fetch_title(
        self: Rc<Self>,
        params: content_source_capnp::FetchTitleParams,
        mut results: content_source_capnp::FetchTitleResults,
    ) -> capnp::Result<()> {
        let params = read_fetch_title_params(params.get()?.get_params()?)?;
        let outcome = self.inner.fetch_title(params).await;
        crate::fetch_stream::write_fetch_title_reply(results.get().init_result(), outcome)
    }

    async fn list_accounts(
        self: Rc<Self>,
        _params: content_source_capnp::ListAccountsParams,
        mut results: content_source_capnp::ListAccountsResults,
    ) -> capnp::Result<()> {
        let outcome = self
            .inner
            .list_accounts()
            .await
            .map(|accounts| SourceAccounts { accounts });
        write_source_accounts_reply(results.get().init_result(), &outcome)
    }

    async fn login_start(
        self: Rc<Self>,
        params: content_source_capnp::LoginStartParams,
        mut results: content_source_capnp::LoginStartResults,
    ) -> capnp::Result<()> {
        let params = read_login_params(params.get()?.get_params()?)?;
        let outcome = self.inner.login_start(params).await;
        write_login_start_reply(results.get().init_result(), &outcome)
    }

    async fn login_complete(
        self: Rc<Self>,
        params: content_source_capnp::LoginCompleteParams,
        mut results: content_source_capnp::LoginCompleteResults,
    ) -> capnp::Result<()> {
        let params = read_login_complete_params(params.get()?.get_params()?)?;
        let outcome = self.inner.login_complete(params).await;
        write_login_reply(results.get().init_result(), &outcome)
    }

    async fn login_request(
        self: Rc<Self>,
        params: content_source_capnp::LoginRequestParams,
        mut results: content_source_capnp::LoginRequestResults,
    ) -> capnp::Result<()> {
        let params = read_sign_in_request(params.get()?.get_params()?)?;
        let outcome = self.inner.login_request(params).await;
        write_sign_in_response_reply(results.get().init_result(), &outcome)
    }

    async fn search_catalog(
        self: Rc<Self>,
        params: content_source_capnp::SearchCatalogParams,
        mut results: content_source_capnp::SearchCatalogResults,
    ) -> capnp::Result<()> {
        let params = read_search_catalog_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .search_catalog(params)
            .await
            .map(|hits| CatalogHits { hits });
        write_catalog_hits_reply(results.get().init_result(), &outcome)
    }

    async fn expand_candidates(
        self: Rc<Self>,
        params: content_source_capnp::ExpandCandidatesParams,
        mut results: content_source_capnp::ExpandCandidatesResults,
    ) -> capnp::Result<()> {
        let params = read_expand_candidates_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .expand_candidates(params)
            .await
            .map(|hits| CatalogHits { hits });
        write_catalog_hits_reply(results.get().init_result(), &outcome)
    }

    async fn purchase_hint(
        self: Rc<Self>,
        params: content_source_capnp::PurchaseHintParams,
        mut results: content_source_capnp::PurchaseHintResults,
    ) -> capnp::Result<()> {
        let params = read_purchase_hint_params(params.get()?.get_params()?)?;
        let outcome = self.inner.purchase_hint_result(params).await;
        write_purchase_hint_reply(results.get().init_result(), &outcome)
    }

    async fn purchase_hints(
        self: Rc<Self>,
        params: content_source_capnp::PurchaseHintsParams,
        mut results: content_source_capnp::PurchaseHintsResults,
    ) -> capnp::Result<()> {
        let params = read_purchase_hints_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .purchase_hints_results(params)
            .await
            .map(|results| PurchaseHintsResult { results });
        write_purchase_hints_reply(results.get().init_result(), &outcome)
    }

    async fn list_deals(
        self: Rc<Self>,
        params: content_source_capnp::ListDealsParams,
        mut results: content_source_capnp::ListDealsResults,
    ) -> capnp::Result<()> {
        let params = read_list_deals_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .list_deals(params)
            .await
            .map(|hits| CatalogHits { hits });
        write_catalog_hits_reply(results.get().init_result(), &outcome)
    }

    async fn health(
        self: Rc<Self>,
        _params: content_source_capnp::HealthParams,
        mut results: content_source_capnp::HealthResults,
    ) -> capnp::Result<()> {
        write_health_reply(results.get().init_result(), self.inner.health().await);
        Ok(())
    }

    async fn diagnose(
        self: Rc<Self>,
        _params: content_source_capnp::DiagnoseParams,
        mut results: content_source_capnp::DiagnoseResults,
    ) -> capnp::Result<()> {
        let outcome = self
            .inner
            .diagnose()
            .await
            .map(|lines| DiagnoseResult { lines });
        write_diagnose_reply(results.get().init_result(), &outcome)
    }

    async fn catalog_detail(
        self: Rc<Self>,
        params: content_source_capnp::CatalogDetailParams,
        mut results: content_source_capnp::CatalogDetailResults,
    ) -> capnp::Result<()> {
        let params = read_catalog_detail_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .catalog_detail(params)
            .await
            .map(|hit| CatalogDetail {
                found: hit.is_some(),
                hit: hit.unwrap_or_default(),
            });
        write_catalog_detail_reply(results.get().init_result(), &outcome)
    }

    async fn list_series(
        self: Rc<Self>,
        params: content_source_capnp::ListSeriesParams,
        mut results: content_source_capnp::ListSeriesResults,
    ) -> capnp::Result<()> {
        let params = read_list_series_params(params.get()?.get_params()?)?;
        let outcome = self.inner.list_series(params).await;
        write_entity_listing_reply(results.get().init_result(), &outcome)
    }

    async fn list_contributor(
        self: Rc<Self>,
        params: content_source_capnp::ListContributorParams,
        mut results: content_source_capnp::ListContributorResults,
    ) -> capnp::Result<()> {
        let params = read_list_contributor_params(params.get()?.get_params()?)?;
        let outcome = self.inner.list_contributor(params).await;
        write_entity_listing_reply(results.get().init_result(), &outcome)
    }

    async fn list_feeds(
        self: Rc<Self>,
        _params: content_source_capnp::ListFeedsParams,
        mut results: content_source_capnp::ListFeedsResults,
    ) -> capnp::Result<()> {
        let outcome = self.inner.list_feeds().await;
        write_feed_list_reply(results.get().init_result(), &outcome)
    }

    async fn read_feed(
        self: Rc<Self>,
        params: content_source_capnp::ReadFeedParams,
        mut results: content_source_capnp::ReadFeedResults,
    ) -> capnp::Result<()> {
        let params = read_read_feed_params(params.get()?.get_params()?)?;
        let outcome = self.inner.read_feed(params).await;
        write_feed_page_reply(results.get().init_result(), &outcome)
    }

    async fn read_personal_state(
        self: Rc<Self>,
        params: content_source_capnp::ReadPersonalStateParams,
        mut results: content_source_capnp::ReadPersonalStateResults,
    ) -> capnp::Result<()> {
        let params = read_read_personal_state_params(params.get()?.get_params()?)?;
        let outcome = self.inner.read_personal_state(params).await;
        write_read_personal_state_reply(results.get().init_result(), &outcome)
    }

    async fn write_personal_state(
        self: Rc<Self>,
        params: content_source_capnp::WritePersonalStateParams,
        mut results: content_source_capnp::WritePersonalStateResults,
    ) -> capnp::Result<()> {
        let params = read_write_personal_state_params(params.get()?.get_params()?)?;
        let outcome = self.inner.write_personal_state(params).await;
        write_write_personal_state_reply(results.get().init_result(), &outcome)
    }

    async fn list_wanted_titles(
        self: Rc<Self>,
        params: content_source_capnp::ListWantedTitlesParams,
        mut results: content_source_capnp::ListWantedTitlesResults,
    ) -> capnp::Result<()> {
        let params = read_list_wanted_titles_params(params.get()?.get_params()?)?;
        let outcome = self.inner.list_wanted_titles(params).await;
        write_wanted_titles_reply(results.get().init_result(), &outcome)
    }

    async fn list_episodes(
        self: Rc<Self>,
        params: content_source_capnp::ListEpisodesParams,
        mut results: content_source_capnp::ListEpisodesResults,
    ) -> capnp::Result<()> {
        let params = read_list_episodes_params(params.get()?.get_params()?)?;
        let outcome = self.inner.list_episodes(params).await;
        write_episode_page_reply(results.get().init_result(), &outcome)
    }

    async fn quality_offers(
        self: Rc<Self>,
        params: content_source_capnp::QualityOffersParams,
        mut results: content_source_capnp::QualityOffersResults,
    ) -> capnp::Result<()> {
        let params = read_quality_offers_params(params.get()?.get_params()?)?;
        let outcome = self.inner.quality_offers(params).await;
        write_quality_offers_reply(results.get().init_result(), &outcome)
    }

    async fn refresh_credentials(
        self: Rc<Self>,
        params: content_source_capnp::RefreshCredentialsParams,
        mut results: content_source_capnp::RefreshCredentialsResults,
    ) -> capnp::Result<()> {
        let params = read_refresh_credentials_params(params.get()?.get_params()?)?;
        let outcome = self.inner.refresh_credentials(params).await;
        write_refresh_credentials_reply(results.get().init_result(), &outcome)
    }

    async fn revoke_account(
        self: Rc<Self>,
        params: content_source_capnp::RevokeAccountParams,
        mut results: content_source_capnp::RevokeAccountResults,
    ) -> capnp::Result<()> {
        let params = read_revoke_account_params(params.get()?.get_params()?)?;
        let mut result = results.get().init_result();
        match self.inner.revoke_account(params).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

struct RemoteLibraryServer {
    inner: Arc<dyn RemoteLibrary>,
}

impl remote_library_capnp::Server for RemoteLibraryServer {
    async fn health(
        self: Rc<Self>,
        _params: remote_library_capnp::HealthParams,
        mut results: remote_library_capnp::HealthResults,
    ) -> capnp::Result<()> {
        write_health_reply(results.get().init_result(), self.inner.health().await);
        Ok(())
    }

    async fn start(
        self: Rc<Self>,
        _params: remote_library_capnp::StartParams,
        mut results: remote_library_capnp::StartResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.start().await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn stop(
        self: Rc<Self>,
        _params: remote_library_capnp::StopParams,
        mut results: remote_library_capnp::StopResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.stop().await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn diagnose(
        self: Rc<Self>,
        _params: remote_library_capnp::DiagnoseParams,
        mut results: remote_library_capnp::DiagnoseResults,
    ) -> capnp::Result<()> {
        let outcome = self
            .inner
            .diagnose()
            .await
            .map(|lines| DiagnoseResult { lines });
        write_diagnose_reply(results.get().init_result(), &outcome)
    }

    async fn scan_library(
        self: Rc<Self>,
        params: remote_library_capnp::ScanLibraryParams,
        mut results: remote_library_capnp::ScanLibraryResults,
    ) -> capnp::Result<()> {
        let params = read_scan_library_params(params.get()?.get_params()?)?;
        let mut result = results.get().init_result();
        match self.inner.scan_library(params).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn sync_listening(
        self: Rc<Self>,
        _params: remote_library_capnp::SyncListeningParams,
        mut results: remote_library_capnp::SyncListeningResults,
    ) -> capnp::Result<()> {
        let outcome = self
            .inner
            .sync_listening()
            .await
            .map(|items| SyncListeningResult { items });
        write_sync_listening_reply(results.get().init_result(), &outcome)
    }

    async fn poll_events(
        self: Rc<Self>,
        params: remote_library_capnp::PollEventsParams,
        mut results: remote_library_capnp::PollEventsResults,
    ) -> capnp::Result<()> {
        // A host that predates the params sends none: a null pointer reads
        // as the default, `ackFollows = false`.
        let params = crate::generated::read_event_poll_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .poll_events(params)
            .await
            .map(|users| EventPollResult { users });
        write_event_poll_reply(results.get().init_result(), &outcome)
    }

    async fn ack_events(
        self: Rc<Self>,
        params: remote_library_capnp::AckEventsParams,
        mut results: remote_library_capnp::AckEventsResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_event_ack_params(params.get()?.get_params()?)?;
        let mut result = results.get().init_result();
        match self.inner.ack_events(params).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn listening_sessions(
        self: Rc<Self>,
        params: remote_library_capnp::ListeningSessionsParams,
        mut results: remote_library_capnp::ListeningSessionsResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_listening_sessions_params(params.get()?.get_params()?)?;
        let outcome = self.inner.listening_sessions(params).await;
        crate::generated::write_listening_sessions_reply(results.get().init_result(), &outcome)
    }
}

/// Serves a guest's [`MetadataProvider`] as the Cap'n Proto `MetadataProvider`.
struct MetadataProviderServer {
    /// The guest implementation every method forwards to.
    inner: Arc<dyn MetadataProvider>,
}

impl metadata_provider_capnp::Server for MetadataProviderServer {
    async fn health(
        self: Rc<Self>,
        _params: metadata_provider_capnp::HealthParams,
        mut results: metadata_provider_capnp::HealthResults,
    ) -> capnp::Result<()> {
        write_health_reply(results.get().init_result(), self.inner.health().await);
        Ok(())
    }

    async fn lookup(
        self: Rc<Self>,
        params: metadata_provider_capnp::LookupParams,
        mut results: metadata_provider_capnp::LookupResults,
    ) -> capnp::Result<()> {
        let params = read_metadata_lookup_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .lookup(params)
            .await
            .map(|records| MetadataRecords { records });
        write_metadata_records_reply(results.get().init_result(), &outcome)
    }

    async fn search(
        self: Rc<Self>,
        params: metadata_provider_capnp::SearchParams,
        mut results: metadata_provider_capnp::SearchResults,
    ) -> capnp::Result<()> {
        let params = read_metadata_search_params(params.get()?.get_params()?)?;
        let outcome = self
            .inner
            .search(params)
            .await
            .map(|records| MetadataRecords { records });
        write_metadata_records_reply(results.get().init_result(), &outcome)
    }

    async fn chapters(
        self: Rc<Self>,
        params: metadata_provider_capnp::ChaptersParams,
        mut results: metadata_provider_capnp::ChaptersResults,
    ) -> capnp::Result<()> {
        let params = read_metadata_chapters_params(params.get()?.get_params()?)?;
        let outcome = self.inner.chapters(params).await;
        write_metadata_chapters_reply(results.get().init_result(), &outcome)
    }

    async fn editions(
        self: Rc<Self>,
        params: metadata_provider_capnp::EditionsParams,
        mut results: metadata_provider_capnp::EditionsResults,
    ) -> capnp::Result<()> {
        let params = read_metadata_editions_params(params.get()?.get_params()?)?;
        let outcome = self.inner.editions(params).await;
        write_metadata_editions_reply(results.get().init_result(), &outcome)
    }

    async fn passages(
        self: Rc<Self>,
        params: metadata_provider_capnp::PassagesParams,
        mut results: metadata_provider_capnp::PassagesResults,
    ) -> capnp::Result<()> {
        let params = read_metadata_passages_params(params.get()?.get_params()?)?;
        let outcome = self.inner.passages(params).await;
        write_metadata_passages_reply(results.get().init_result(), &outcome)
    }

    async fn person(
        self: Rc<Self>,
        params: metadata_provider_capnp::PersonParams,
        mut results: metadata_provider_capnp::PersonResults,
    ) -> capnp::Result<()> {
        let params = read_metadata_person_params(params.get()?.get_params()?)?;
        let outcome = self.inner.person(params).await;
        write_metadata_person_reply(results.get().init_result(), &outcome)
    }
}

/// Serves a guest's [`MetadataFiles`] as the Cap'n Proto `MetadataFiles`.
struct MetadataFilesServer {
    /// The guest implementation every method forwards to.
    inner: Arc<dyn MetadataFiles>,
}

impl metadata_files_capnp::Server for MetadataFilesServer {
    async fn health(
        self: Rc<Self>,
        _params: metadata_files_capnp::HealthParams,
        mut results: metadata_files_capnp::HealthResults,
    ) -> capnp::Result<()> {
        write_health_reply(results.get().init_result(), self.inner.health().await);
        Ok(())
    }

    async fn parse(
        self: Rc<Self>,
        params: metadata_files_capnp::ParseParams,
        mut results: metadata_files_capnp::ParseResults,
    ) -> capnp::Result<()> {
        let params =
            crate::generated::read_metadata_file_parse_params(params.get()?.get_params()?)?;
        let outcome = self.inner.parse(params).await;
        crate::generated::write_metadata_file_parse_reply(results.get().init_result(), &outcome)
    }

    async fn render(
        self: Rc<Self>,
        params: metadata_files_capnp::RenderParams,
        mut results: metadata_files_capnp::RenderResults,
    ) -> capnp::Result<()> {
        let params =
            crate::generated::read_metadata_file_render_params(params.get()?.get_params()?)?;
        let outcome = self.inner.render(params).await;
        crate::generated::write_metadata_file_render_reply(results.get().init_result(), &outcome)
    }
}

/// Serves a guest's [`Notifier`] as the Cap'n Proto `Notifier`.
struct NotifierServer {
    /// The guest implementation every method forwards to.
    inner: Arc<dyn Notifier>,
}

impl notifier_capnp::Server for NotifierServer {
    async fn health(
        self: Rc<Self>,
        _params: notifier_capnp::HealthParams,
        mut results: notifier_capnp::HealthResults,
    ) -> capnp::Result<()> {
        write_health_reply(results.get().init_result(), self.inner.health().await);
        Ok(())
    }

    async fn send(
        self: Rc<Self>,
        params: notifier_capnp::SendParams,
        mut results: notifier_capnp::SendResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_notify_send_params(params.get()?.get_params()?)?;
        let outcome = self.inner.send(params).await;
        crate::generated::write_notify_send_reply(results.get().init_result(), &outcome)
    }

    async fn validate_destination(
        self: Rc<Self>,
        params: notifier_capnp::ValidateDestinationParams,
        mut results: notifier_capnp::ValidateDestinationResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_notify_validate_params(params.get()?.get_params()?)?;
        let outcome = self.inner.validate_destination(params).await;
        crate::generated::write_notify_validate_reply(results.get().init_result(), &outcome)
    }

    async fn check_deliverability(
        self: Rc<Self>,
        params: notifier_capnp::CheckDeliverabilityParams,
        mut results: notifier_capnp::CheckDeliverabilityResults,
    ) -> capnp::Result<()> {
        let params =
            crate::generated::read_notify_deliverability_params(params.get()?.get_params()?)?;
        let outcome = self.inner.check_deliverability(params).await;
        crate::generated::write_notify_deliverability_reply(results.get().init_result(), &outcome)
    }
}

/// Host-side server for the [`NotificationRaiser`] handed to a guest on
/// `Bindings.notify`. Every raise and report is checked
/// ([`crate::notifications::check_raise_params`],
/// [`crate::notifications::check_report_params`]) before the host's router
/// or delivery log sees it.
struct NotificationRaiserServer {
    /// The host router entry every raise forwards to.
    inner: Arc<dyn NotificationRaiser>,
}

impl notification_raiser_capnp::Server for NotificationRaiserServer {
    async fn raise(
        self: Rc<Self>,
        params: notification_raiser_capnp::RaiseParams,
        mut results: notification_raiser_capnp::RaiseResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_notify_raise_params(params.get()?.get_params()?)?;
        let outcome = match crate::notifications::check_raise_params(&params) {
            Ok(()) => self.inner.raise(params).await,
            Err(err) => Err(err.into()),
        };
        crate::generated::write_notify_raise_reply(results.get().init_result(), &outcome)
    }

    async fn report(
        self: Rc<Self>,
        params: notification_raiser_capnp::ReportParams,
        mut results: notification_raiser_capnp::ReportResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_notify_report_params(params.get()?.get_params()?)?;
        let outcome = match crate::notifications::check_report_params(&params) {
            Ok(()) => self.inner.report(params).await,
            Err(err) => Err(err.into()),
        };
        crate::generated::write_notify_report_reply(results.get().init_result(), &outcome)
    }
}

/// Serves a guest's [`AiModels`] as the Cap'n Proto `AiModels`.
struct AiModelsServer {
    /// The guest implementation every method forwards to.
    inner: Arc<dyn AiModels>,
}

impl ai_models_capnp::Server for AiModelsServer {
    async fn health(
        self: Rc<Self>,
        _params: ai_models_capnp::HealthParams,
        mut results: ai_models_capnp::HealthResults,
    ) -> capnp::Result<()> {
        write_health_reply(results.get().init_result(), self.inner.health().await);
        Ok(())
    }

    async fn models(
        self: Rc<Self>,
        _params: ai_models_capnp::ModelsParams,
        mut results: ai_models_capnp::ModelsResults,
    ) -> capnp::Result<()> {
        let outcome = self.inner.models().await;
        crate::generated::write_ai_models_reply(results.get().init_result(), &outcome)
    }

    async fn run(
        self: Rc<Self>,
        params: ai_models_capnp::RunParams,
        mut results: ai_models_capnp::RunResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_ai_run_params(params.get()?.get_params()?)?;
        let outcome = self.inner.run(params).await;
        crate::generated::write_ai_run_reply(results.get().init_result(), &outcome)
    }
}

/// Host-side server for the [`AiRunner`] handed to a guest on
/// `Bindings.ai`. Every run is checked
/// ([`crate::ai::check_binding_run_params`]) before the host's model
/// router sees it.
struct AiRunnerServer {
    /// The host router entry every run forwards to.
    inner: Arc<dyn AiRunner>,
}

impl ai_runner_capnp::Server for AiRunnerServer {
    async fn run(
        self: Rc<Self>,
        params: ai_runner_capnp::RunParams,
        mut results: ai_runner_capnp::RunResults,
    ) -> capnp::Result<()> {
        let params = crate::generated::read_ai_run_params(params.get()?.get_params()?)?;
        let outcome = match crate::ai::check_binding_run_params(&params) {
            Ok(_) => self.inner.run(params).await,
            Err(err) => Err(err.into()),
        };
        crate::generated::write_ai_run_reply(results.get().init_result(), &outcome)
    }
}

/// Serves a guest's [`MediaDownloader`] as the Cap'n Proto `MediaDownloader`.
struct MediaDownloaderServer {
    /// The guest implementation every method forwards to.
    inner: Arc<dyn MediaDownloader>,
    /// Stream window for the host sink handed to the guest.
    window: u32,
}

impl media_downloader_capnp::Server for MediaDownloaderServer {
    async fn health(
        self: Rc<Self>,
        _params: media_downloader_capnp::HealthParams,
        mut results: media_downloader_capnp::HealthResults,
    ) -> capnp::Result<()> {
        write_health_reply(results.get().init_result(), self.inner.health().await);
        Ok(())
    }

    async fn download_media(
        self: Rc<Self>,
        params: media_downloader_capnp::DownloadMediaParams,
        mut results: media_downloader_capnp::DownloadMediaResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let request = read_media_download_params(p.get_params()?)?;
        let sink = p
            .get_sink()
            .map_err(|_| capnp::Error::failed("missing cover sink".into()))?;
        let outcome = self
            .inner
            .download_media(request, Box::new(DestinationClient::new(sink, self.window)))
            .await
            .map(|downloads| DownloadResults { downloads });
        write_download_results_reply(results.get().init_result(), &outcome)
    }
}

struct OidcServer {
    inner: Arc<dyn Oidc>,
}

impl oidc_capnp::Server for OidcServer {
    async fn clients(
        self: Rc<Self>,
        _params: oidc_capnp::ClientsParams,
        mut results: oidc_capnp::ClientsResults,
    ) -> capnp::Result<()> {
        let result = results.get().init_result();
        match self.inner.clients().await {
            Ok(clients) => fill_oidc_clients(result.init_ok(), &clients)?,
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn authenticate_user(
        self: Rc<Self>,
        params: oidc_capnp::AuthenticateUserParams,
        mut results: oidc_capnp::AuthenticateUserResults,
    ) -> capnp::Result<()> {
        let params = read_authenticate_user_params(params.get()?.get_params()?)?;
        let outcome = self.inner.authenticate_user(params).await;
        write_external_user_reply(results.get().init_result(), &outcome)
    }
}

struct PluginCliServer {
    inner: Arc<dyn PluginCli>,
}

impl plugin_cli_capnp::Server for PluginCliServer {
    async fn describe(
        self: Rc<Self>,
        _params: plugin_cli_capnp::DescribeParams,
        mut results: plugin_cli_capnp::DescribeResults,
    ) -> capnp::Result<()> {
        let outcome = self.inner.describe().await;
        write_cli_schema_reply(results.get().init_result(), &outcome)
    }

    async fn invoke(
        self: Rc<Self>,
        params: plugin_cli_capnp::InvokeParams,
        mut results: plugin_cli_capnp::InvokeResults,
    ) -> capnp::Result<()> {
        let params = read_cli_invoke_params(params.get()?.get_params()?)?;
        let outcome = self.inner.invoke(params).await;
        write_cli_invoke_reply(results.get().init_result(), &outcome)
    }
}

struct EventConsumerServer {
    inner: Arc<dyn EventConsumer>,
}

impl event_consumer_capnp::Server for EventConsumerServer {
    async fn event(
        self: Rc<Self>,
        params: event_consumer_capnp::EventParams,
        mut results: event_consumer_capnp::EventResults,
    ) -> capnp::Result<()> {
        let list = params.get()?.get_batch()?.get_events()?;
        let mut batch = Vec::with_capacity(list.len() as usize);
        if list.len() > MAX_LIST_PAGE {
            write_error(
                results.get().init_result().init_err(),
                &PluginError::payload_too_large(format!(
                    "event batch of {} exceeds {MAX_LIST_PAGE}",
                    list.len()
                )),
            );
            return Ok(());
        }
        for r in list.iter() {
            match read_domain_event(r) {
                Ok(event) => batch.push(event),
                Err(err) => {
                    write_error(results.get().init_result().init_err(), &err);
                    return Ok(());
                }
            }
        }
        let expected = batch.len();
        let outcome = match self.inner.event(batch).await {
            Ok(results) if results.len() != expected => Err(PluginError::internal(format!(
                "event batch returned {} results for {expected} events",
                results.len()
            ))),
            Ok(results) => match results.iter().find_map(|r| match r {
                EventResult::Suspended {
                    checkpoint_json, ..
                } if checkpoint_json.len() > MAX_CHECKPOINT_BYTES as usize => {
                    Some(checkpoint_json.len())
                }
                _ => None,
            }) {
                Some(len) => Err(PluginError::payload_too_large(format!(
                    "checkpoint of {len} bytes exceeds {MAX_CHECKPOINT_BYTES}"
                ))),
                None => Ok(results),
            },
            Err(err) => Err(err),
        };
        let result = results.get().init_result();
        match outcome {
            Ok(items) => {
                let mut list = result.init_ok(u32_len(items.len())?);
                for (i, item) in items.iter().enumerate() {
                    write_event_result(list.reborrow().get(u32_len(i)?), item);
                }
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

/// Host-side server for an [`EventPublisher`] handed to a guest on
/// `Bindings.events`.
struct EventPublisherServer {
    inner: Arc<dyn EventPublisher>,
}

impl event_publisher_capnp::Server for EventPublisherServer {
    async fn publish(
        self: Rc<Self>,
        params: event_publisher_capnp::PublishParams,
        mut results: event_publisher_capnp::PublishResults,
    ) -> capnp::Result<()> {
        let event = read_plugin_event(params.get()?.get_event()?)?;
        let outcome = if event.payload.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
            Err(PluginError::payload_too_large(format!(
                "event payload of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                event.payload.len()
            )))
        } else {
            self.inner.publish(event).await
        };
        write_publish_reply(results.get().init_result(), &outcome)
    }

    async fn read(
        self: Rc<Self>,
        params: event_publisher_capnp::ReadParams,
        mut results: event_publisher_capnp::ReadResults,
    ) -> capnp::Result<()> {
        let outcome = match read_event_read_request(params.get()?.get_request()?) {
            Ok(request) => self.inner.read(request).await,
            Err(err) => Err(err),
        };
        write_event_read_reply(results.get().init_result(), &outcome)
    }
}

/// Guest-side server for the `[[queues.consumers]]` trigger.
struct QueueConsumerServer {
    inner: Arc<dyn QueueConsumer>,
}

impl queue_consumer_capnp::Server for QueueConsumerServer {
    async fn queue(
        self: Rc<Self>,
        params: queue_consumer_capnp::QueueParams,
        mut results: queue_consumer_capnp::QueueResults,
    ) -> capnp::Result<()> {
        let batch = crate::generated::read_queue_batch(params.get()?.get_batch()?)?;
        let outcome = if batch.messages.len() > MAX_LIST_PAGE as usize {
            Err(PluginError::payload_too_large(format!(
                "queue batch of {} exceeds {MAX_LIST_PAGE}",
                batch.messages.len()
            )))
        } else if let Some(len) = batch
            .messages
            .iter()
            .map(|m| m.body.len())
            .find(|len| *len > MAX_EVENT_PAYLOAD_BYTES as usize)
        {
            Err(PluginError::payload_too_large(format!(
                "queue message body of {len} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}"
            )))
        } else {
            let expected = batch.messages.len();
            match self.inner.queue(batch).await {
                Ok(results) if results.len() != expected => Err(PluginError::internal(format!(
                    "queue batch returned {} results for {expected} messages",
                    results.len()
                ))),
                Ok(results) => Ok(crate::QueueBatchOk { results }),
                Err(err) => Err(err),
            }
        };
        crate::generated::write_queue_batch_reply(results.get().init_result(), &outcome)
    }
}

/// Guest-side server for the `[triggers] crons` trigger.
struct ScheduledHandlerServer {
    /// The guest's handler.
    inner: Arc<dyn ScheduledHandler>,
}

impl scheduled_handler_capnp::Server for ScheduledHandlerServer {
    async fn scheduled(
        self: Rc<Self>,
        params: scheduled_handler_capnp::ScheduledParams,
        mut results: scheduled_handler_capnp::ScheduledResults,
    ) -> capnp::Result<()> {
        let params = params.get()?;
        let controller = crate::generated::read_scheduled_controller(params.get_controller()?)?;
        let cancel: Box<dyn Cancellation> = if params.has_cancel() {
            Box::new(CancellationClient {
                client: params.get_cancel()?,
            })
        } else {
            Box::new(NeverCancel)
        };
        let mut result = results.get().init_result();
        match self.inner.scheduled(controller, cancel).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

/// Host-side server for a [`QueueProducer`] handed to a guest on
/// `Bindings.queues`.
struct QueueProducerServer {
    inner: Arc<dyn QueueProducer>,
}

impl queue_producer_capnp::Server for QueueProducerServer {
    async fn send(
        self: Rc<Self>,
        params: queue_producer_capnp::SendParams,
        mut results: queue_producer_capnp::SendResults,
    ) -> capnp::Result<()> {
        let message = crate::generated::read_queue_send_message(params.get()?.get_message()?)?;
        let outcome = if message.body.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
            Err(PluginError::payload_too_large(format!(
                "queue message body of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                message.body.len()
            )))
        } else {
            self.inner.send(message).await
        };
        crate::generated::write_queue_send_reply(results.get().init_result(), &outcome)
    }

    async fn send_batch(
        self: Rc<Self>,
        params: queue_producer_capnp::SendBatchParams,
        mut results: queue_producer_capnp::SendBatchResults,
    ) -> capnp::Result<()> {
        let params = params.get()?;
        let list = params.get_messages()?;
        let delay_seconds = params.get_delay_seconds();
        let outcome = if list.len() > MAX_LIST_PAGE {
            Err(PluginError::payload_too_large(format!(
                "queue send batch of {} exceeds {MAX_LIST_PAGE}",
                list.len()
            )))
        } else {
            let mut messages = Vec::with_capacity(list.len() as usize);
            let mut oversized = None;
            for r in list.iter() {
                let message = crate::generated::read_queue_send_message(r)?;
                if message.body.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
                    oversized = Some(message.body.len());
                    break;
                }
                messages.push(message);
            }
            match oversized {
                Some(len) => Err(PluginError::payload_too_large(format!(
                    "queue message body of {len} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}"
                ))),
                None => self.inner.send_batch(messages, delay_seconds).await,
            }
        };
        crate::generated::write_queue_send_reply(results.get().init_result(), &outcome)
    }
}

/// Host-side server for a [`KvNamespace`] handed to a guest on
/// `Bindings.kv`. Key, value, and metadata caps are enforced here before the
/// host store sees the call; the store applies the namespace's own tighter
/// `max_value_bytes` and key-count limits.
struct KvNamespaceServer {
    inner: Arc<dyn KvNamespace>,
}

/// Fails closed when a KV key is empty or longer than `maxKvKeyBytes`.
///
/// # Errors
///
/// `invalidParams` for an empty key, `payloadTooLarge` for an oversized one.
fn check_kv_key(key: &str) -> Result<()> {
    if key.is_empty() {
        return Err(PluginError::invalid_params("kv key must not be empty"));
    }
    if key.len() > MAX_KV_KEY_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "kv key of {} bytes exceeds {MAX_KV_KEY_BYTES}",
            key.len()
        )));
    }
    Ok(())
}

/// Fails closed when a KV value or its metadata exceeds the ABI caps.
///
/// # Errors
///
/// `payloadTooLarge` when the value or the metadata is over its cap.
fn check_kv_put(value: &[u8], options: &crate::KvPutOptions) -> Result<()> {
    if value.len() > MAX_KV_VALUE_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "kv value of {} bytes exceeds {MAX_KV_VALUE_BYTES}",
            value.len()
        )));
    }
    if options.metadata.len() > MAX_KV_METADATA_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "kv metadata of {} bytes exceeds {MAX_KV_METADATA_BYTES}",
            options.metadata.len()
        )));
    }
    Ok(())
}

impl kv_namespace_capnp::Server for KvNamespaceServer {
    async fn get(
        self: Rc<Self>,
        params: kv_namespace_capnp::GetParams,
        mut results: kv_namespace_capnp::GetResults,
    ) -> capnp::Result<()> {
        let key = params.get()?.get_key()?.to_str()?.to_string();
        let outcome = match check_kv_key(&key) {
            Err(err) => Err(err),
            Ok(()) => self.inner.get(key).await,
        };
        crate::generated::write_kv_get_reply(results.get().init_result(), &outcome)
    }

    async fn put(
        self: Rc<Self>,
        params: kv_namespace_capnp::PutParams,
        mut results: kv_namespace_capnp::PutResults,
    ) -> capnp::Result<()> {
        let p = params.get()?;
        let key = p.get_key()?.to_str()?.to_string();
        let value = p.get_value()?.to_vec();
        let options = crate::generated::read_kv_put_options(p.get_options()?)?;
        let outcome = match check_kv_key(&key).and_then(|()| check_kv_put(&value, &options)) {
            Err(err) => Err(err),
            Ok(()) => self.inner.put(key, value, options).await,
        };
        crate::generated::write_kv_put_reply(results.get().init_result(), &outcome)
    }

    async fn delete(
        self: Rc<Self>,
        params: kv_namespace_capnp::DeleteParams,
        mut results: kv_namespace_capnp::DeleteResults,
    ) -> capnp::Result<()> {
        let key = params.get()?.get_key()?.to_str()?.to_string();
        let outcome = match check_kv_key(&key) {
            Err(err) => Err(err),
            Ok(()) => self.inner.delete(key).await,
        };
        crate::generated::write_kv_delete_reply(results.get().init_result(), &outcome)
    }

    async fn list(
        self: Rc<Self>,
        params: kv_namespace_capnp::ListParams,
        mut results: kv_namespace_capnp::ListResults,
    ) -> capnp::Result<()> {
        let options = crate::generated::read_kv_list_options(params.get()?.get_options()?)?;
        let outcome = if options.limit > MAX_LIST_PAGE {
            Err(PluginError::invalid_params(format!(
                "kv list limit of {} exceeds {MAX_LIST_PAGE}",
                options.limit
            )))
        } else {
            self.inner.list(options).await
        };
        crate::generated::write_kv_list_reply(results.get().init_result(), &outcome)
    }
}

struct DatabaseServer {
    inner: Arc<dyn Database>,
}

impl database_capnp::Server for DatabaseServer {
    async fn open_session(
        self: Rc<Self>,
        _params: database_capnp::OpenSessionParams,
        mut results: database_capnp::OpenSessionResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.open_session().await {
            Ok(session) => {
                let client: adapter_database_session_capnp::Client =
                    capnp_rpc::new_client(AdapterDatabaseSessionServer {
                        inner: Arc::from(session),
                        #[cfg(feature = "host")]
                        host: self.inner.host_session().map(Arc::from),
                    });
                result.set_ok(client);
            }
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn drop_unit(
        self: Rc<Self>,
        params: database_capnp::DropUnitParams,
        mut results: database_capnp::DropUnitResults,
    ) -> capnp::Result<()> {
        let unit_ref = params
            .get()?
            .get_unit_ref()
            .ok()
            .map(text_of)
            .unwrap_or_default();
        let mut result = results.get().init_result();
        match self.inner.drop_unit(&unit_ref).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

struct AdapterDatabaseSessionServer {
    inner: Arc<dyn AdapterDatabaseSession>,
    #[cfg(feature = "host")]
    host: Option<Arc<dyn HostAdapterDatabaseSession>>,
}

impl adapter_database_session_capnp::Server for AdapterDatabaseSessionServer {
    async fn capabilities(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::CapabilitiesParams,
        mut results: adapter_database_session_capnp::CapabilitiesResults,
    ) -> capnp::Result<()> {
        crate::db_rpc::write_db_capabilities_reply(
            results.get().init_result(),
            self.inner.capabilities().await,
        );
        Ok(())
    }

    async fn execute(
        self: Rc<Self>,
        params: adapter_database_session_capnp::ExecuteParams,
        mut results: adapter_database_session_capnp::ExecuteResults,
    ) -> capnp::Result<()> {
        let request = params
            .get()?
            .get_request()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_adapter_execute_request(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        crate::db_rpc::write_execute_result_reply(
            results.get().init_result(),
            self.inner.execute(request).await,
        );
        Ok(())
    }

    async fn execute_streamed(
        self: Rc<Self>,
        params: adapter_database_session_capnp::ExecuteStreamedParams,
        mut results: adapter_database_session_capnp::ExecuteStreamedResults,
    ) -> capnp::Result<()> {
        let request = params
            .get()?
            .get_request()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_adapter_execute_request(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        let outcome = settle_inline_reply(self.inner.execute_streamed(request).await).await;
        write_execute_stream_reply(results.get().init_result(), outcome);
        Ok(())
    }

    async fn close(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::CloseParams,
        mut results: adapter_database_session_capnp::CloseResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.close().await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn bootstrap(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::BootstrapParams,
        mut results: adapter_database_session_capnp::BootstrapResults,
    ) -> capnp::Result<()> {
        crate::db_rpc::write_db_bootstrap_reply(
            results.get().init_result(),
            self.inner.bootstrap().await,
        );
        Ok(())
    }

    async fn export_identity(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::ExportIdentityParams,
        mut results: adapter_database_session_capnp::ExportIdentityResults,
    ) -> capnp::Result<()> {
        crate::db_rpc::write_identity_export_reply(
            results.get().init_result(),
            self.inner.export_identity().await,
        );
        Ok(())
    }

    async fn import_identity(
        self: Rc<Self>,
        params: adapter_database_session_capnp::ImportIdentityParams,
        mut results: adapter_database_session_capnp::ImportIdentityResults,
    ) -> capnp::Result<()> {
        let rows = params
            .get()?
            .get_rows()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_identity_list(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        let mut result = results.get().init_result();
        match self.inner.import_identity(&rows).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn list_user_relations(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::ListUserRelationsParams,
        mut results: adapter_database_session_capnp::ListUserRelationsResults,
    ) -> capnp::Result<()> {
        crate::db_rpc::write_user_relations_reply(
            results.get().init_result(),
            self.inner.list_user_relations().await,
        );
        Ok(())
    }

    async fn prepare_unit_restore(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::PrepareUnitRestoreParams,
        mut results: adapter_database_session_capnp::PrepareUnitRestoreResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.prepare_unit_restore().await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn drop_user_relations(
        self: Rc<Self>,
        params: adapter_database_session_capnp::DropUserRelationsParams,
        mut results: adapter_database_session_capnp::DropUserRelationsResults,
    ) -> capnp::Result<()> {
        let names = params
            .get()?
            .get_names()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_text_list(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        let mut result = results.get().init_result();
        match self.inner.drop_user_relations(&names).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn assert_restore_constraints(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::AssertRestoreConstraintsParams,
        mut results: adapter_database_session_capnp::AssertRestoreConstraintsResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.assert_restore_constraints().await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn open_read_view(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::OpenReadViewParams,
        mut results: adapter_database_session_capnp::OpenReadViewResults,
    ) -> capnp::Result<()> {
        crate::db_rpc::write_unit_handle_reply(
            results.get().init_result(),
            self.inner.open_read_view().await,
        );
        Ok(())
    }

    async fn open_staged_unit(
        self: Rc<Self>,
        _params: adapter_database_session_capnp::OpenStagedUnitParams,
        mut results: adapter_database_session_capnp::OpenStagedUnitResults,
    ) -> capnp::Result<()> {
        crate::db_rpc::write_unit_handle_reply(
            results.get().init_result(),
            self.inner.open_staged_unit().await,
        );
        Ok(())
    }

    async fn execute_on_handle(
        self: Rc<Self>,
        params: adapter_database_session_capnp::ExecuteOnHandleParams,
        mut results: adapter_database_session_capnp::ExecuteOnHandleResults,
    ) -> capnp::Result<()> {
        let params = params.get()?;
        let handle = text_of(params.get_handle()?);
        let request = params
            .get_request()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_adapter_execute_request(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        crate::db_rpc::write_execute_result_reply(
            results.get().init_result(),
            self.inner.execute_on_handle(&handle, request).await,
        );
        Ok(())
    }

    async fn export_handle_identity(
        self: Rc<Self>,
        params: adapter_database_session_capnp::ExportHandleIdentityParams,
        mut results: adapter_database_session_capnp::ExportHandleIdentityResults,
    ) -> capnp::Result<()> {
        let handle = text_of(params.get()?.get_handle()?);
        crate::db_rpc::write_identity_export_reply(
            results.get().init_result(),
            self.inner.export_handle_identity(&handle).await,
        );
        Ok(())
    }

    async fn import_handle_identity(
        self: Rc<Self>,
        params: adapter_database_session_capnp::ImportHandleIdentityParams,
        mut results: adapter_database_session_capnp::ImportHandleIdentityResults,
    ) -> capnp::Result<()> {
        let params = params.get()?;
        let handle = text_of(params.get_handle()?);
        let rows = params
            .get_rows()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_identity_list(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        let mut result = results.get().init_result();
        match self.inner.import_handle_identity(&handle, &rows).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn assert_handle_constraints(
        self: Rc<Self>,
        params: adapter_database_session_capnp::AssertHandleConstraintsParams,
        mut results: adapter_database_session_capnp::AssertHandleConstraintsResults,
    ) -> capnp::Result<()> {
        let handle = text_of(params.get()?.get_handle()?);
        let mut result = results.get().init_result();
        match self.inner.assert_handle_constraints(&handle).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn commit_staged_unit(
        self: Rc<Self>,
        params: adapter_database_session_capnp::CommitStagedUnitParams,
        mut results: adapter_database_session_capnp::CommitStagedUnitResults,
    ) -> capnp::Result<()> {
        let handle = text_of(params.get()?.get_handle()?);
        crate::db_rpc::write_staged_commit_reply(
            results.get().init_result(),
            self.inner.commit_staged_unit(&handle).await,
        );
        Ok(())
    }

    async fn close_handle(
        self: Rc<Self>,
        params: adapter_database_session_capnp::CloseHandleParams,
        mut results: adapter_database_session_capnp::CloseHandleResults,
    ) -> capnp::Result<()> {
        let handle = text_of(params.get()?.get_handle()?);
        let mut result = results.get().init_result();
        match self.inner.close_handle(&handle).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn subscribe(
        self: Rc<Self>,
        params: adapter_database_session_capnp::SubscribeParams,
        mut results: adapter_database_session_capnp::SubscribeResults,
    ) -> capnp::Result<()> {
        let list = params.get()?.get_channels()?;
        let parsed = if list.len() > crate::db_notify::MAX_SUBSCRIPTION_CHANNELS {
            Err(PluginError::invalid_params(format!(
                "subscribe names at most {} channels",
                crate::db_notify::MAX_SUBSCRIPTION_CHANNELS
            )))
        } else {
            list.iter()
                .map(|name| crate::SubscriptionChannel::parse(&text_of(name.map_err(from_capnp)?)))
                .collect::<Result<Vec<_>>>()
                .and_then(|channels| {
                    crate::db_notify::validate_subscribe_channels(&channels).map(|()| channels)
                })
        };
        let outcome = match parsed {
            Ok(channels) => self.inner.subscribe(&channels).await,
            Err(err) => Err(err),
        };
        crate::db_rpc::write_subscription_reply(results.get().init_result(), outcome);
        Ok(())
    }

    async fn await_notifications(
        self: Rc<Self>,
        params: adapter_database_session_capnp::AwaitNotificationsParams,
        mut results: adapter_database_session_capnp::AwaitNotificationsResults,
    ) -> capnp::Result<()> {
        let params = params.get()?;
        let subscription = crate::DbSubscriptionId(text_of(params.get_subscription()?));
        let wait_ms = params
            .get_wait_ms()
            .min(crate::db_notify::MAX_NOTIFICATION_WAIT_MS);
        crate::db_rpc::write_notifications_reply(
            results.get().init_result(),
            self.inner.await_notifications(&subscription, wait_ms).await,
        );
        Ok(())
    }

    async fn unsubscribe(
        self: Rc<Self>,
        params: adapter_database_session_capnp::UnsubscribeParams,
        mut results: adapter_database_session_capnp::UnsubscribeResults,
    ) -> capnp::Result<()> {
        let subscription = crate::DbSubscriptionId(text_of(params.get()?.get_subscription()?));
        let mut result = results.get().init_result();
        match self.inner.unsubscribe(&subscription).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn open_snapshot(
        self: Rc<Self>,
        params: adapter_database_session_capnp::OpenSnapshotParams,
        mut results: adapter_database_session_capnp::OpenSnapshotResults,
    ) -> capnp::Result<()> {
        let lifetime_ms = params.get()?.get_lifetime_millis();
        crate::db_rpc::write_unit_handle_reply(
            results.get().init_result(),
            self.inner
                .open_snapshot(crate::SnapshotOptions { lifetime_ms })
                .await,
        );
        Ok(())
    }

    async fn begin_transaction(
        self: Rc<Self>,
        params: adapter_database_session_capnp::BeginTransactionParams,
        mut results: adapter_database_session_capnp::BeginTransactionResults,
    ) -> capnp::Result<()> {
        let params = params.get()?;
        let options = crate::TransactionOptions {
            lifetime_ms: params.get_lifetime_millis(),
            label: params.get_label().ok().map(text_of).unwrap_or_default(),
        };
        crate::db_rpc::write_unit_handle_reply(
            results.get().init_result(),
            self.inner.begin_transaction(options).await,
        );
        Ok(())
    }

    async fn commit_transaction(
        self: Rc<Self>,
        params: adapter_database_session_capnp::CommitTransactionParams,
        mut results: adapter_database_session_capnp::CommitTransactionResults,
    ) -> capnp::Result<()> {
        let handle = text_of(params.get()?.get_handle()?);
        let mut result = results.get().init_result();
        match self.inner.commit_transaction(&handle).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn rollback_transaction(
        self: Rc<Self>,
        params: adapter_database_session_capnp::RollbackTransactionParams,
        mut results: adapter_database_session_capnp::RollbackTransactionResults,
    ) -> capnp::Result<()> {
        let handle = text_of(params.get()?.get_handle()?);
        let mut result = results.get().init_result();
        match self.inner.rollback_transaction(&handle).await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

#[cfg(feature = "host")]
impl host_adapter_database_session_capnp::Server for AdapterDatabaseSessionServer {
    async fn execute(
        self: Rc<Self>,
        params: host_adapter_database_session_capnp::ExecuteParams,
        mut results: host_adapter_database_session_capnp::ExecuteResults,
    ) -> capnp::Result<()> {
        let request = params
            .get()?
            .get_request()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_adapter_execute_request(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        crate::db_rpc::write_execute_result_reply(
            results.get().init_result(),
            match &self.host {
                Some(host) => host.execute(request).await,
                None => Err(PluginError::unsupported("host execute not implemented")),
            },
        );
        Ok(())
    }
}

struct GuestDatabaseServer {
    inner: Arc<dyn GuestDatabase>,
}

impl guest_database_capnp::Server for GuestDatabaseServer {
    async fn execute(
        self: Rc<Self>,
        params: guest_database_capnp::ExecuteParams,
        mut results: guest_database_capnp::ExecuteResults,
    ) -> capnp::Result<()> {
        let request = params
            .get()?
            .get_request()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_execute_request(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        crate::db_rpc::write_execute_result_reply(
            results.get().init_result(),
            self.inner.execute(request).await,
        );
        Ok(())
    }

    async fn close(
        self: Rc<Self>,
        _params: guest_database_capnp::CloseParams,
        mut results: guest_database_capnp::CloseResults,
    ) -> capnp::Result<()> {
        let mut result = results.get().init_result();
        match self.inner.close().await {
            Ok(()) => result.set_ok(()),
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }

    async fn limits(
        self: Rc<Self>,
        _params: guest_database_capnp::LimitsParams,
        mut results: guest_database_capnp::LimitsResults,
    ) -> capnp::Result<()> {
        crate::db_rpc::write_db_capabilities_reply(
            results.get().init_result(),
            self.inner.limits().await,
        );
        Ok(())
    }

    async fn execute_streamed(
        self: Rc<Self>,
        params: guest_database_capnp::ExecuteStreamedParams,
        mut results: guest_database_capnp::ExecuteStreamedResults,
    ) -> capnp::Result<()> {
        let request = params
            .get()?
            .get_request()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                crate::db_rpc::read_execute_request(r)
                    .map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        let outcome = settle_inline_reply(self.inner.execute_streamed(request).await).await;
        write_execute_stream_reply(results.get().init_result(), outcome);
        Ok(())
    }
}

struct JobRunnerServer {
    inner: Arc<dyn JobRunner>,
    window: u32,
}

impl JobRunnerServer {
    fn new(inner: Arc<dyn JobRunner>, window: u32) -> Self {
        Self { inner, window }
    }
}

impl job_runner_capnp::Server for JobRunnerServer {
    async fn job(
        self: Rc<Self>,
        params: job_runner_capnp::JobParams,
        mut results: job_runner_capnp::JobResults,
    ) -> capnp::Result<()> {
        let c = params.get()?.get_controller()?;
        let invocation = c
            .get_invocation()
            .map_err(|err| capnp::Error::failed(err.to_string()))
            .and_then(|r| {
                read_job_invocation(r).map_err(|err| capnp::Error::failed(err.to_string()))
            })?;
        let input = c
            .get_input()
            .ok()
            .ok_or_else(|| capnp::Error::failed("missing input source".into()))?;
        let output = c
            .get_output()
            .ok()
            .ok_or_else(|| capnp::Error::failed("missing output destination".into()))?;
        let progress: Arc<dyn ProgressSink> = match c.get_progress().ok() {
            Some(client) => Arc::new(ProgressClient { client }),
            None => Arc::new(NullProgress),
        };
        let cancel: Box<dyn Cancellation> = match c.get_cancel().ok() {
            Some(client) => Box::new(CancellationClient { client }),
            None => Box::new(NeverCancel),
        };
        let controller = JobController {
            invocation,
            input: Box::new(SourceClient::new(input, self.window)),
            output: Box::new(DestinationClient::new(output, self.window)),
            progress: Box::new(ProgressArc(progress)),
            cancel,
        };
        let result = results.get().init_result();
        match self.inner.job(controller).await {
            Ok(outcome) => fill_job_outcome(result.init_ok(), &outcome)?,
            Err(err) => write_error(result.init_err(), &err),
        }
        Ok(())
    }
}

struct NullProgress;

#[async_trait::async_trait(?Send)]
impl ProgressSink for NullProgress {
    async fn report(&self, _percent: f32, _message: &str) -> Result<()> {
        Ok(())
    }
}

struct ProgressClient {
    client: progress_sink::Client,
}

#[async_trait::async_trait(?Send)]
impl ProgressSink for ProgressClient {
    async fn report(&self, percent: f32, message: &str) -> Result<()> {
        let mut req = self.client.report_request();
        req.get().set_percent(percent);
        req.get().set_message(message);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            empty_reply::Ok(()) => Ok(()),
            empty_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }
}

struct ProgressArc(Arc<dyn ProgressSink>);

#[async_trait::async_trait(?Send)]
impl ProgressSink for ProgressArc {
    async fn report(&self, percent: f32, message: &str) -> Result<()> {
        self.0.report(percent, message).await
    }
}

/// Host-side [`Bindings`]: plain values plus host-served capabilities the
/// guest receives on `open`.
pub struct HostBindings {
    /// `CONFIG` / `SECRETS` / adapter bootstrap.
    pub values: BindingValues,
    /// `EVENTS` publisher; `None` unless `[[events.producers]]` is granted.
    pub events: Option<Arc<dyn EventPublisher>>,
    /// Named plugin-owned `[[databases]]` sessions.
    pub databases: Vec<(String, Arc<dyn GuestDatabase>)>,
    /// Invocation-wide cancellation (fence / lease loss).
    pub cancel: Arc<dyn Cancellation>,
    /// `WORK_FS` object storage; `None` unless `[work_fs]` is granted.
    pub storage: Option<Arc<dyn Destination>>,
    /// Named `[[queues.producers]]` producers as `(binding, queue, producer)`.
    pub queues: Vec<(String, String, Arc<dyn QueueProducer>)>,
    /// Named `[[kv_namespaces]]` namespaces as `(binding, namespace, kv)`.
    pub kv: Vec<(String, String, Arc<dyn KvNamespace>)>,
    /// Named `[[buckets]]` bindings as `(binding, bucket)`; the host wraps
    /// each destination so the guest sees only the operator's prefix.
    pub buckets: Vec<(String, Arc<dyn Destination>)>,
    /// Named `[[metrics.datasets]]` writers as `(binding, dataset)`.
    pub metrics_datasets: Vec<(String, Arc<dyn crate::MetricsDataset>)>,
    /// `SOCKETS` broker link; `None` unless `[sockets]` is granted.
    pub sockets: Option<Arc<dyn crate::Sockets>>,
    /// `WEBHOOKS` store; `None` unless the manifest declares `[[webhooks]]`.
    pub webhooks: Option<Arc<dyn crate::Webhooks>>,
    /// `NOTIFY` raiser; `None` unless the manifest declares
    /// `[[notifications.types]]`.
    pub notify: Option<Arc<dyn NotificationRaiser>>,
    /// `ORIGIN`: the library; `None` unless the plugin is the active relay
    /// ingress.
    pub origin: Option<Arc<dyn crate::Origin>>,
    /// `AI` model runner; `None` unless the manifest declares `[ai] calls`
    /// and the operator approved it.
    pub ai: Option<Arc<dyn AiRunner>>,
    /// `ACTIVITY`; `None` unless a scope of `[bindings.activity.*]` was
    /// approved.
    pub activity: Option<Arc<dyn crate::Activity>>,
    /// `PATRONS`; `None` unless a scope of `[bindings.patrons]` was
    /// approved.
    pub patrons: Option<Arc<dyn crate::Patrons>>,
    /// `LIBRARY`; `None` unless a scope of `[bindings.library.*]` was
    /// approved.
    pub library: Option<Arc<dyn crate::Library>>,
    /// `DISCOVER`; `None` unless a scope of `[bindings.discover.*]` was
    /// approved.
    pub discover: Option<Arc<dyn crate::Discover>>,
}

impl HostBindings {
    /// Bindings with only plain values and no cancellation source.
    #[must_use]
    pub fn from_values(values: BindingValues) -> Self {
        Self {
            values,
            events: None,
            databases: Vec::new(),
            cancel: Arc::new(NeverCancel),
            storage: None,
            queues: Vec::new(),
            kv: Vec::new(),
            buckets: Vec::new(),
            metrics_datasets: Vec::new(),
            sockets: None,
            webhooks: None,
            notify: None,
            origin: None,
            ai: None,
            activity: None,
            patrons: None,
            library: None,
            discover: None,
        }
    }
}

impl Default for HostBindings {
    fn default() -> Self {
        Self::from_values(BindingValues::default())
    }
}

/// Typed clients for the entrypoints a guest exported from `open`. `None`
/// means the guest did not export that entrypoint.
#[derive(Default)]
pub struct OpenedEntrypoints {
    /// `[[events.consumers]]` trigger.
    pub event_consumer: Option<EventConsumerClient>,
    /// `[triggers] jobs` trigger.
    pub job_runner: Option<JobRunnerClient>,
    /// `storefront` entrypoint.
    pub storefront: Option<ContentSourceClient>,
    /// `storage` entrypoint.
    pub storage: Option<DestinationClient>,
    /// `databaseAdapter` entrypoint.
    pub database_adapter: Option<DatabaseClient>,
    /// `remoteLibrary` entrypoint.
    pub remote_library: Option<RemoteLibraryClient>,
    /// `cli` entrypoint.
    pub cli: Option<PluginCliClient>,
    /// `oidc` entrypoint.
    pub oidc: Option<OidcClient>,
    /// `[[queues.consumers]]` trigger.
    pub queue_consumer: Option<QueueConsumerClient>,
    /// `[triggers] crons` trigger.
    pub scheduled_handler: Option<ScheduledHandlerClient>,
    /// `metadata` entrypoint.
    pub metadata: Option<MetadataProviderClient>,
    /// `mediaDownload` entrypoint.
    pub media_download: Option<MediaDownloaderClient>,
    /// `[sockets]` handler.
    pub socket_handler: Option<SocketHandlerClient>,
    /// `[[webhooks]]` handler.
    pub webhook_handler: Option<WebhookHandlerClient>,
    /// `metadataFiles` entrypoint.
    pub metadata_files: Option<MetadataFilesClient>,
    /// `notifier` entrypoint.
    pub notifier: Option<NotifierClient>,
    /// `ingress` entrypoint.
    pub ingress: Option<IngressClient>,
    /// `ai` entrypoint.
    pub ai: Option<AiModelsClient>,
    /// `provisioning` entrypoint.
    pub provisioning: Option<ProvisioningClient>,
    /// `observabilityDestination` entrypoint.
    pub observability_destination: Option<ObservabilityDestinationClient>,
}

/// Host bootstrap client for a plugin vat.
#[derive(Clone)]
pub struct PluginClient {
    client: plugin_worker::Client,
    /// Negotiated stream window.
    pub window: u32,
    /// Negotiated scalar / list limits.
    pub limits: ScalarLimits,
}

impl PluginClient {
    /// Wraps a bootstrap client.
    #[must_use]
    pub fn new(client: plugin_worker::Client, window: u32) -> Self {
        let window = window.clamp(1, MAX_STREAM_WINDOW_BYTES);
        Self {
            client,
            window,
            limits: ScalarLimits {
                max_scalar_bytes: crate::limits::MAX_SCALAR_BYTES,
                max_stream_window_bytes: window,
                max_list_page: MAX_LIST_PAGE,
            },
        }
    }

    /// Applies negotiated limits (stream window + list page).
    #[must_use]
    pub fn with_limits(mut self, limits: ScalarLimits) -> Self {
        self.limits = limits;
        self.window = limits
            .max_stream_window_bytes
            .clamp(1, MAX_STREAM_WINDOW_BYTES);
        self
    }

    /// Calls `describe`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails or `apiVersion` is not
    /// [`crate::limits::PRODUCT_API_VERSION`].
    pub async fn describe(&self) -> Result<PluginDescribe> {
        let req = self.client.describe_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        let m = match result.which().map_err(from_capnp)? {
            describe_reply::Ok(m) => m.map_err(from_capnp)?,
            describe_reply::Err(err) => return Err(read_error(err.map_err(from_capnp)?)),
        };
        if m.get_api_version() != crate::limits::PRODUCT_API_VERSION {
            return Err(PluginError::unsupported(format!(
                "unsupported apiVersion {}",
                m.get_api_version()
            )));
        }
        read_describe(m)
    }

    /// Opens the exported entrypoints for `invocation` with host-granted
    /// `bindings`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails or the guest refuses the open.
    pub async fn open(
        &self,
        invocation: &Invocation,
        bindings: HostBindings,
    ) -> Result<OpenedEntrypoints> {
        let mut req = self.client.open_request();
        {
            let mut p = req.get();
            write_invocation(p.reborrow().init_invocation(), invocation).map_err(from_capnp)?;
            let mut b = p.init_bindings();
            write_extensible_config(b.reborrow().init_config(), &bindings.values.config);
            write_extensible_config(b.reborrow().init_secrets(), &bindings.values.secrets);
            write_database_adapter_config(b.reborrow().init_adapter(), &bindings.values.adapter)
                .map_err(from_capnp)?;
            write_network_grant(b.reborrow().init_network(), &bindings.values.network);
            let host_env = crate::bound_host_env(bindings.values.host_env.clone());
            if !host_env.is_empty() {
                let len = u32::try_from(host_env.len()).unwrap_or(0);
                write_host_values(b.reborrow().init_host_env(len), &host_env);
            }
            let host_files = crate::bound_host_files(bindings.values.host_files.clone());
            if !host_files.is_empty() {
                let len = u32::try_from(host_files.len()).unwrap_or(0);
                write_host_values(b.reborrow().init_host_files(len), &host_files);
            }
            if !bindings.values.scopes.is_empty() {
                let count = u32::try_from(bindings.values.scopes.len())
                    .map_err(|_| PluginError::invalid_params("too many consent scopes"))?;
                let mut list = b.reborrow().init_scopes(count);
                for (index, scope) in (0..count).zip(&bindings.values.scopes) {
                    list.set(index, scope.as_str());
                }
            }
            if let Some(events) = bindings.events {
                b.set_events(capnp_rpc::new_client(EventPublisherServer {
                    inner: events,
                }));
            }
            if !bindings.databases.is_empty() {
                let count = u32::try_from(bindings.databases.len())
                    .map_err(|_| PluginError::invalid_params("too many database bindings"))?;
                let mut list = b.reborrow().init_databases(count);
                for (i, (name, db)) in bindings.databases.into_iter().enumerate() {
                    let mut entry = list.reborrow().get(u32::try_from(i).unwrap_or(u32::MAX));
                    entry.set_name(&name);
                    entry.set_database(capnp_rpc::new_client(GuestDatabaseServer { inner: db }));
                }
            }
            b.set_cancel(capnp_rpc::new_client(CancellationServer {
                inner: bindings.cancel,
            }));
            if let Some(storage) = bindings.storage {
                b.set_storage(capnp_rpc::new_client(DestinationServer::new(
                    storage,
                    self.window,
                )));
            }
            if !bindings.queues.is_empty() {
                let count = u32::try_from(bindings.queues.len())
                    .map_err(|_| PluginError::invalid_params("too many queue bindings"))?;
                let mut list = b.reborrow().init_queues(count);
                for (i, (name, queue, producer)) in bindings.queues.into_iter().enumerate() {
                    let mut entry = list.reborrow().get(u32::try_from(i).unwrap_or(u32::MAX));
                    entry.set_name(&name);
                    entry.set_queue(&queue);
                    entry.set_producer(capnp_rpc::new_client(QueueProducerServer {
                        inner: producer,
                    }));
                }
            }
            if !bindings.kv.is_empty() {
                let count = u32::try_from(bindings.kv.len())
                    .map_err(|_| PluginError::invalid_params("too many kv bindings"))?;
                let mut list = b.reborrow().init_kv(count);
                for (i, (name, namespace, kv)) in bindings.kv.into_iter().enumerate() {
                    let mut entry = list.reborrow().get(u32::try_from(i).unwrap_or(u32::MAX));
                    entry.set_name(&name);
                    entry.set_namespace(&namespace);
                    entry.set_kv(capnp_rpc::new_client(KvNamespaceServer { inner: kv }));
                }
            }
            if !bindings.buckets.is_empty() {
                let count = u32::try_from(bindings.buckets.len())
                    .map_err(|_| PluginError::invalid_params("too many bucket bindings"))?;
                let mut list = b.reborrow().init_buckets(count);
                for (i, (name, bucket)) in bindings.buckets.into_iter().enumerate() {
                    let mut entry = list.reborrow().get(u32::try_from(i).unwrap_or(u32::MAX));
                    entry.set_name(&name);
                    entry.set_bucket(capnp_rpc::new_client(DestinationServer::new(
                        bucket,
                        self.window,
                    )));
                }
            }
            if !bindings.metrics_datasets.is_empty() {
                let count = u32::try_from(bindings.metrics_datasets.len()).map_err(|_| {
                    PluginError::invalid_params("too many metrics dataset bindings")
                })?;
                let mut list = b.reborrow().init_metrics_datasets(count);
                for (i, (name, dataset)) in bindings.metrics_datasets.into_iter().enumerate() {
                    let mut entry = list.reborrow().get(u32::try_from(i).unwrap_or(u32::MAX));
                    entry.set_name(&name);
                    entry.set_dataset(capnp_rpc::new_client(
                        metrics_datasets_glue::MetricsDatasetServer { inner: dataset },
                    ));
                }
            }
            if let Some(sockets) = bindings.sockets {
                b.reborrow()
                    .set_sockets(capnp_rpc::new_client(sockets_glue::SocketsServer {
                        inner: sockets,
                    }));
            }
            if let Some(webhooks) = bindings.webhooks {
                b.reborrow()
                    .set_webhooks(capnp_rpc::new_client(webhooks_glue::WebhooksServer {
                        inner: webhooks,
                    }));
            }
            if let Some(notify) = bindings.notify {
                b.reborrow()
                    .set_notify(capnp_rpc::new_client(NotificationRaiserServer {
                        inner: notify,
                    }));
            }
            if let Some(origin) = bindings.origin {
                b.reborrow()
                    .set_origin(capnp_rpc::new_client(origin_glue::OriginServer {
                        inner: origin,
                        window: self.window,
                    }));
            }
            if let Some(ai) = bindings.ai {
                b.reborrow()
                    .set_ai(capnp_rpc::new_client(AiRunnerServer { inner: ai }));
            }
            if let Some(activity) = bindings.activity {
                b.reborrow()
                    .set_activity(capnp_rpc::new_client(activity_glue::ActivityServer {
                        inner: activity,
                    }));
            }
            if let Some(patrons) = bindings.patrons {
                b.reborrow()
                    .set_patrons(capnp_rpc::new_client(activity_glue::PatronsServer {
                        inner: patrons,
                    }));
            }
            if let Some(library) = bindings.library {
                b.reborrow()
                    .set_library(capnp_rpc::new_client(library_glue::LibraryServer {
                        inner: library,
                    }));
            }
            if let Some(discover) = bindings.discover {
                b.reborrow()
                    .set_discover(capnp_rpc::new_client(library_glue::DiscoverServer {
                        inner: discover,
                    }));
            }
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            entrypoints_reply::Ok(eps) => self
                .read_entrypoints(eps.map_err(from_capnp)?)
                .map_err(from_capnp),
            entrypoints_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    /// Wrap every non-null entrypoint capability in its typed client.
    ///
    /// # Errors
    ///
    /// Returns the Cap'n Proto error when a capability pointer is malformed.
    fn read_entrypoints(&self, eps: entrypoints::Reader<'_>) -> capnp::Result<OpenedEntrypoints> {
        Ok(OpenedEntrypoints {
            event_consumer: if eps.has_event_consumer() {
                Some(EventConsumerClient {
                    client: eps.get_event_consumer()?,
                })
            } else {
                None
            },
            job_runner: if eps.has_job_runner() {
                Some(JobRunnerClient {
                    client: eps.get_job_runner()?,
                    window: self.window,
                })
            } else {
                None
            },
            storefront: if eps.has_storefront() {
                Some(ContentSourceClient {
                    client: eps.get_storefront()?,
                })
            } else {
                None
            },
            storage: if eps.has_storage() {
                Some(
                    DestinationClient::new(eps.get_storage()?, self.window)
                        .with_max_list_page(self.limits.max_list_page),
                )
            } else {
                None
            },
            database_adapter: if eps.has_database_adapter() {
                Some(DatabaseClient {
                    client: eps.get_database_adapter()?,
                })
            } else {
                None
            },
            remote_library: if eps.has_remote_library() {
                Some(RemoteLibraryClient {
                    client: eps.get_remote_library()?,
                })
            } else {
                None
            },
            cli: if eps.has_cli() {
                Some(PluginCliClient {
                    client: eps.get_cli()?,
                })
            } else {
                None
            },
            oidc: if eps.has_oidc() {
                Some(OidcClient {
                    client: eps.get_oidc()?,
                })
            } else {
                None
            },
            queue_consumer: if eps.has_queue_consumer() {
                Some(QueueConsumerClient {
                    client: eps.get_queue_consumer()?,
                })
            } else {
                None
            },
            scheduled_handler: if eps.has_scheduled_handler() {
                Some(ScheduledHandlerClient {
                    client: eps.get_scheduled_handler()?,
                })
            } else {
                None
            },
            metadata: if eps.has_metadata() {
                Some(MetadataProviderClient {
                    client: eps.get_metadata()?,
                })
            } else {
                None
            },
            media_download: if eps.has_media_download() {
                Some(MediaDownloaderClient::new(
                    eps.get_media_download()?,
                    self.window,
                ))
            } else {
                None
            },
            socket_handler: if eps.has_socket_handler() {
                Some(SocketHandlerClient::new(eps.get_socket_handler()?))
            } else {
                None
            },
            webhook_handler: if eps.has_webhook_handler() {
                Some(WebhookHandlerClient::new(eps.get_webhook_handler()?))
            } else {
                None
            },
            metadata_files: if eps.has_metadata_files() {
                Some(MetadataFilesClient::new(eps.get_metadata_files()?))
            } else {
                None
            },
            notifier: if eps.has_notifier() {
                Some(NotifierClient::new(eps.get_notifier()?))
            } else {
                None
            },
            ingress: if eps.has_ingress() {
                Some(IngressClient::new(eps.get_ingress()?))
            } else {
                None
            },
            ai: if eps.has_ai() {
                Some(AiModelsClient::new(eps.get_ai()?))
            } else {
                None
            },
            provisioning: if eps.has_provisioning() {
                Some(ProvisioningClient::new(eps.get_provisioning()?))
            } else {
                None
            },
            observability_destination: if eps.has_observability_destination() {
                Some(ObservabilityDestinationClient::new(
                    eps.get_observability_destination()?,
                ))
            } else {
                None
            },
        })
    }

    /// Complete ordered plugin-owned migration sequence for one named binding.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails.
    pub async fn database_migrations(&self, binding: &str) -> Result<Vec<PluginMigration>> {
        let mut req = self.client.database_migrations_request();
        req.get().set_binding(binding);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            plugin_migrations_reply::Ok(ok) => read_plugin_migrations(ok.map_err(from_capnp)?),
            plugin_migrations_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    /// Asks the guest to release its resources (`PluginWorker.shutdown`).
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails or the guest reports one.
    pub async fn shutdown(&self) -> Result<()> {
        let req = self.client.shutdown_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }
}

/// Decode a health success/error union.
///
/// # Errors
///
/// Returns the nested [`PluginError`] or a Cap'n Proto read failure.
fn read_health_reply(result: health_reply::Reader<'_>) -> Result<HealthOk> {
    match result.which().map_err(from_capnp)? {
        health_reply::Ok(ok) => {
            let ok = ok.map_err(from_capnp)?;
            Ok(HealthOk {
                ok: ok.get_ok(),
                detail: text_of(ok.get_detail().map_err(from_capnp)?),
            })
        }
        health_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
    }
}

/// `reply.get()?.get_result()?` for any `(result :T)` method response.
macro_rules! reply_result {
    ($reply:expr) => {
        $reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?
    };
}

/// Decodes a `listFeeds` reply, counting the feeds before reading them.
///
/// Each pointer is followed once: a workerd reply is read with a
/// traversal budget the size of the message, so reading the list a second
/// time to count it would exhaust the budget on a valid reply.
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_FEEDS`] feeds, the
/// guest's own error, or `unavailable` for a malformed message.
fn decode_feed_list_reply(
    reply: crate::plugin_capnp::feed_list_reply::Reader<'_>,
) -> Result<FeedList> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::feed_list_reply::Ok(list) => {
            let feeds = list.and_then(|l| l.get_feeds()).map_err(from_capnp)?;
            let count = feeds.len();
            if usize::try_from(count).map_or(true, |n| n > crate::MAX_FEEDS) {
                return Err(PluginError::new(
                    crate::PluginErrorCode::LimitExceeded,
                    format!(
                        "listFeeds named {count} feeds; at most {} are allowed",
                        crate::MAX_FEEDS
                    ),
                ));
            }
            let feeds = feeds
                .iter()
                .map(crate::read_feed_descriptor)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            Ok(FeedList { feeds })
        }
        crate::plugin_capnp::feed_list_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
    }
}

/// A reply's text field as an owned string.
///
/// # Errors
///
/// Returns `unavailable` for a malformed pointer or invalid UTF-8.
fn reply_text(text: capnp::Result<capnp::text::Reader<'_>>) -> Result<String> {
    text.and_then(|t| Ok(t.to_str()?.to_owned()))
        .map_err(from_capnp)
}

/// A reply's optional data field: `None` when empty, as the generated
/// readers decode it.
///
/// # Errors
///
/// Returns `unavailable` for a malformed pointer.
fn reply_data(data: capnp::Result<capnp::data::Reader<'_>>) -> Result<Option<Vec<u8>>> {
    let data = data.map_err(from_capnp)?;
    Ok((!data.is_empty()).then(|| data.to_vec()))
}

/// Refuses a personal-state reply list longer than
/// [`crate::MAX_PERSONAL_STATE_BATCH`] before any element is read.
///
/// # Errors
///
/// Returns `LimitExceeded` naming `method` and `count`.
fn check_personal_state_count(method: &str, count: u32) -> Result<()> {
    if usize::try_from(count).map_or(true, |n| n > crate::MAX_PERSONAL_STATE_BATCH) {
        return Err(PluginError::new(
            crate::PluginErrorCode::LimitExceeded,
            format!(
                "{method} sent {count} items; at most {} are allowed",
                crate::MAX_PERSONAL_STATE_BATCH
            ),
        ));
    }
    Ok(())
}

/// Decodes a `readPersonalState` reply, counting the entries before reading
/// them so a guest cannot make the host decode an unbounded list.
///
/// Each pointer is followed once, as in [`decode_feed_list_reply`]: the
/// counted list is the one read, so a valid reply fits a traversal budget
/// the size of its message.
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_PERSONAL_STATE_BATCH`]
/// entries, the guest's own error, or `unavailable` for a malformed message.
fn decode_read_personal_state_reply(
    reply: crate::plugin_capnp::read_personal_state_reply::Reader<'_>,
) -> Result<ReadPersonalStateResult> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::read_personal_state_reply::Ok(ok) => {
            let ok = ok.map_err(from_capnp)?;
            let entries = ok.get_entries().map_err(from_capnp)?;
            check_personal_state_count("readPersonalState", entries.len())?;
            let entries = entries
                .iter()
                .map(crate::read_personal_state_entry)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            Ok(ReadPersonalStateResult {
                entries,
                next_cursor: reply_text(ok.get_next_cursor())?,
                sync_token: reply_text(ok.get_sync_token())?,
                refreshed_credentials: reply_data(ok.get_refreshed_credentials())?,
            })
        }
        crate::plugin_capnp::read_personal_state_reply::Err(err) => {
            Err(read_error(err.map_err(from_capnp)?))
        }
    }
}

/// Decodes a `listWantedTitles` reply, counting the titles before reading
/// them, as [`decode_read_personal_state_reply`] does.
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_WANTED_TITLES`]
/// titles, the guest's own error, or `unavailable` for a malformed message.
fn decode_wanted_titles_reply(
    reply: crate::plugin_capnp::wanted_titles_reply::Reader<'_>,
) -> Result<WantedTitles> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::wanted_titles_reply::Ok(ok) => {
            let ok = ok.map_err(from_capnp)?;
            let titles = ok.get_titles().map_err(from_capnp)?;
            if usize::try_from(titles.len()).map_or(true, |n| n > crate::MAX_WANTED_TITLES) {
                return Err(PluginError::new(
                    crate::PluginErrorCode::LimitExceeded,
                    format!(
                        "listWantedTitles sent {} titles; at most {} are allowed",
                        titles.len(),
                        crate::MAX_WANTED_TITLES
                    ),
                ));
            }
            let titles = titles
                .iter()
                .map(crate::read_wanted_title)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            Ok(WantedTitles {
                titles,
                next_cursor: reply_text(ok.get_next_cursor())?,
                refreshed_credentials: reply_data(ok.get_refreshed_credentials())?,
            })
        }
        crate::plugin_capnp::wanted_titles_reply::Err(err) => {
            Err(read_error(err.map_err(from_capnp)?))
        }
    }
}

/// Decodes a `listEpisodes` reply, counting the episodes before reading
/// them, as [`decode_read_personal_state_reply`] does.
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_EPISODE_PAGE`]
/// episodes, the guest's own error, or `unavailable` for a malformed message.
fn decode_episode_page_reply(
    reply: crate::plugin_capnp::episode_page_reply::Reader<'_>,
) -> Result<EpisodePage> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::episode_page_reply::Ok(ok) => {
            let ok = ok.map_err(from_capnp)?;
            let episodes = ok.get_episodes().map_err(from_capnp)?;
            if usize::try_from(episodes.len()).map_or(true, |n| n > crate::MAX_EPISODE_PAGE) {
                return Err(PluginError::new(
                    crate::PluginErrorCode::LimitExceeded,
                    format!(
                        "listEpisodes sent {} episodes; at most {} are allowed",
                        episodes.len(),
                        crate::MAX_EPISODE_PAGE
                    ),
                ));
            }
            let episodes = episodes
                .iter()
                .map(crate::read_episode)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            let link = |text| reply_text(text).map(|t| (!t.is_empty()).then_some(t));
            Ok(EpisodePage {
                show: crate::read_scan_book(ok.get_show().map_err(from_capnp)?)
                    .map_err(from_capnp)?,
                episodes,
                next_cursor: reply_text(ok.get_next_cursor())?,
                token: reply_text(ok.get_token())?,
                unchanged: ok.get_unchanged(),
                next_check_ms: ok.get_next_check_ms(),
                ended: ok.get_ended(),
                moved_to: link(ok.get_moved_to())?,
                website: link(ok.get_website())?,
                personal: ok.get_personal(),
            })
        }
        crate::plugin_capnp::episode_page_reply::Err(err) => {
            Err(read_error(err.map_err(from_capnp)?))
        }
    }
}

/// Decodes a `writePersonalState` reply, counting the outcomes first, as
/// [`decode_read_personal_state_reply`] does.
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_PERSONAL_STATE_BATCH`]
/// outcomes, the guest's own error, or `unavailable` for a malformed message.
fn decode_write_personal_state_reply(
    reply: crate::plugin_capnp::write_personal_state_reply::Reader<'_>,
) -> Result<WritePersonalStateResult> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::write_personal_state_reply::Ok(ok) => {
            let ok = ok.map_err(from_capnp)?;
            let outcomes = ok.get_outcomes().map_err(from_capnp)?;
            check_personal_state_count("writePersonalState", outcomes.len())?;
            let outcomes = outcomes
                .iter()
                .map(crate::read_personal_write_outcome)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            let text = |text: capnp::Result<capnp::text::Reader<'_>>| -> Result<Option<String>> {
                let text = text.and_then(|t| Ok(t.to_string()?)).map_err(from_capnp)?;
                Ok((!text.is_empty()).then_some(text))
            };
            Ok(WritePersonalStateResult {
                outcomes,
                refreshed_credentials: reply_data(ok.get_refreshed_credentials())?,
                stop_code: text(ok.get_stop_code())?,
                stop_message: text(ok.get_stop_message())?,
                stop_retry_after_ms: Some(ok.get_stop_retry_after_ms()).filter(|ms| *ms > 0),
            })
        }
        crate::plugin_capnp::write_personal_state_reply::Err(err) => {
            Err(read_error(err.map_err(from_capnp)?))
        }
    }
}

/// Decodes a `readFeed` reply, counting the entries before reading them.
///
/// Each pointer is followed once, for the reason given on
/// [`decode_feed_list_reply`].
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_FEED_PAGE`] entries,
/// the guest's own error, or `unavailable` for a malformed message.
fn decode_feed_page_reply(
    reply: crate::plugin_capnp::feed_page_reply::Reader<'_>,
) -> Result<FeedPage> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::feed_page_reply::Ok(page) => {
            let page = page.map_err(from_capnp)?;
            let entries = page.get_entries().map_err(from_capnp)?;
            let count = entries.len();
            if usize::try_from(count).map_or(true, |n| n > crate::MAX_FEED_PAGE) {
                return Err(PluginError::new(
                    crate::PluginErrorCode::LimitExceeded,
                    format!(
                        "readFeed sent {count} entries; at most {} are allowed",
                        crate::MAX_FEED_PAGE
                    ),
                ));
            }
            let entries = entries
                .iter()
                .map(crate::read_feed_entry)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            // `$optional` text: empty means absent.
            let text = |t: capnp::Result<capnp::text::Reader<'_>>| -> Result<Option<String>> {
                let s = t.and_then(|t| Ok(t.to_str()?)).map_err(from_capnp)?;
                Ok((!s.is_empty()).then(|| s.to_owned()))
            };
            Ok(FeedPage {
                list_date: text(page.get_list_date())?,
                entries,
                next_cursor: text(page.get_next_cursor())?,
            })
        }
        crate::plugin_capnp::feed_page_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
    }
}

/// Decodes a `MetadataProvider.editions` reply, counting its groups before
/// reading them, so a guest cannot make the host decode an unbounded list.
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_METADATA_EDITION_IDS`]
/// groups, the guest's own error, or `unavailable` for a malformed message.
fn decode_metadata_editions_reply(
    reply: crate::plugin_capnp::metadata_editions_reply::Reader<'_>,
) -> Result<MetadataEditions> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::metadata_editions_reply::Ok(editions) => {
            let groups = editions.and_then(|e| e.get_groups()).map_err(from_capnp)?;
            let count = groups.len();
            if usize::try_from(count).map_or(true, |n| n > crate::MAX_METADATA_EDITION_IDS) {
                return Err(PluginError::new(
                    crate::PluginErrorCode::LimitExceeded,
                    format!(
                        "editions sent {count} groups; at most {} are allowed",
                        crate::MAX_METADATA_EDITION_IDS
                    ),
                ));
            }
            let groups = groups
                .iter()
                .map(crate::read_metadata_edition_group)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            Ok(MetadataEditions { groups })
        }
        crate::plugin_capnp::metadata_editions_reply::Err(err) => {
            Err(read_error(err.map_err(from_capnp)?))
        }
    }
}

/// Decodes a `MetadataProvider.passages` reply, counting its passages
/// before reading them, so a guest cannot make the host decode an unbounded
/// list.
///
/// # Errors
///
/// Returns `LimitExceeded` for more than [`crate::MAX_PASSAGES`] passages,
/// the guest's own error, or `unavailable` for a malformed message.
fn decode_metadata_passages_reply(
    reply: crate::plugin_capnp::metadata_passages_reply::Reader<'_>,
) -> Result<MetadataPassages> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::metadata_passages_reply::Ok(passages) => {
            let list = passages
                .and_then(|p| p.get_passages())
                .map_err(from_capnp)?;
            let count = list.len();
            if usize::try_from(count).map_or(true, |n| n > crate::MAX_PASSAGES) {
                return Err(PluginError::new(
                    crate::PluginErrorCode::LimitExceeded,
                    format!(
                        "passages sent {count} passages; at most {} are allowed",
                        crate::MAX_PASSAGES
                    ),
                ));
            }
            let passages = list
                .iter()
                .map(crate::read_metadata_passage)
                .collect::<capnp::Result<Vec<_>>>()
                .map_err(from_capnp)?;
            Ok(MetadataPassages { passages })
        }
        crate::plugin_capnp::metadata_passages_reply::Err(err) => {
            Err(read_error(err.map_err(from_capnp)?))
        }
    }
}

/// Decodes a `MetadataProvider.person` reply, counting its lists before
/// reading them, so a guest cannot make the host decode an unbounded list.
///
/// # Errors
///
/// Returns `LimitExceeded` for a list over [`crate::MAX_PERSON_ENTRIES`],
/// the guest's own error, or `unavailable` for a malformed message.
fn decode_metadata_person_reply(
    reply: crate::plugin_capnp::metadata_person_reply::Reader<'_>,
) -> Result<MetadataPerson> {
    match reply.which().map_err(from_capnp)? {
        crate::plugin_capnp::metadata_person_reply::Ok(person) => {
            crate::metadata_person::read_bounded(person.map_err(from_capnp)?)
        }
        crate::plugin_capnp::metadata_person_reply::Err(err) => {
            Err(read_error(err.map_err(from_capnp)?))
        }
    }
}

/// Cap'n Proto client for [`ContentSource`].
#[derive(Clone)]
pub struct ContentSourceClient {
    client: content_source_capnp::Client,
}

impl ContentSourceClient {
    /// Wraps a `ContentSource` capability client (any transport that yields one, including
    /// the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: content_source_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl ContentSource for ContentSourceClient {
    async fn login(&self, params: LoginParams) -> Result<LoginResult> {
        let mut req = self.client.login_request();
        write_login_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_login_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn scan(&self, params: ScanParams) -> Result<ScanPage> {
        let mut req = self.client.scan_request();
        write_scan_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_scan_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn fetch_title(&self, params: FetchTitleParams) -> Result<PlainFetch> {
        let mut req = self.client.fetch_title_request();
        write_fetch_title_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::fetch_stream::read_fetch_title_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn list_accounts(&self) -> Result<Vec<SourceAccount>> {
        let req = self.client.list_accounts_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_source_accounts_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.accounts)
    }
    async fn login_start(&self, params: LoginParams) -> Result<LoginStartResult> {
        let mut req = self.client.login_start_request();
        write_login_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_login_start_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn login_complete(&self, params: LoginCompleteParams) -> Result<LoginResult> {
        let mut req = self.client.login_complete_request();
        write_login_complete_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_login_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn login_request(&self, params: SignInRequest) -> Result<SignInResponse> {
        let mut req = self.client.login_request_request();
        write_sign_in_request(req.get().init_params(), &params).map_err(from_capnp)?;
        // A guest built before the method answers `Unimplemented`: it cannot
        // serve a sign-in on the library's origin.
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported(
                    "ContentSource.loginRequest is not implemented by this guest",
                )
            } else {
                from_capnp(err)
            }
        })?;
        read_sign_in_response_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn search_catalog(&self, params: SearchCatalogParams) -> Result<Vec<CatalogHit>> {
        let mut req = self.client.search_catalog_request();
        write_search_catalog_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_catalog_hits_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.hits)
    }
    async fn expand_candidates(&self, params: ExpandCandidatesParams) -> Result<Vec<CatalogHit>> {
        let mut req = self.client.expand_candidates_request();
        write_expand_candidates_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_catalog_hits_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.hits)
    }
    async fn purchase_hint(&self, params: PurchaseHintParams) -> Result<Option<PurchaseHint>> {
        let result = self.purchase_hint_result(params).await?;
        Ok(result.found.then_some(result.hint))
    }
    async fn purchase_hint_result(&self, params: PurchaseHintParams) -> Result<PurchaseHintResult> {
        let mut req = self.client.purchase_hint_request();
        write_purchase_hint_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_purchase_hint_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn purchase_hints_results(
        &self,
        params: PurchaseHintsParams,
    ) -> Result<Vec<PurchaseHintResult>> {
        let mut req = self.client.purchase_hints_request();
        write_purchase_hints_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_purchase_hints_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.results)
    }
    async fn list_deals(&self, params: ListDealsParams) -> Result<Vec<CatalogHit>> {
        let mut req = self.client.list_deals_request();
        write_list_deals_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_catalog_hits_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.hits)
    }
    async fn catalog_detail(&self, params: CatalogDetailParams) -> Result<Option<CatalogHit>> {
        let mut req = self.client.catalog_detail_request();
        write_catalog_detail_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_catalog_detail_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.found.then_some(ok.hit))
    }
    async fn list_series(&self, params: ListSeriesParams) -> Result<EntityListing> {
        let mut req = self.client.list_series_request();
        write_list_series_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("listSeries", err))?;
        read_entity_listing_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn list_contributor(&self, params: ListContributorParams) -> Result<EntityListing> {
        let mut req = self.client.list_contributor_request();
        write_list_contributor_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("listContributor", err))?;
        read_entity_listing_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn list_feeds(&self) -> Result<FeedList> {
        let req = self.client.list_feeds_request();
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("listFeeds", err))?;
        decode_feed_list_reply(reply_result!(reply))
    }
    async fn read_feed(&self, params: ReadFeedParams) -> Result<FeedPage> {
        let mut req = self.client.read_feed_request();
        write_read_feed_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("readFeed", err))?;
        decode_feed_page_reply(reply_result!(reply))
    }
    async fn read_personal_state(
        &self,
        params: ReadPersonalStateParams,
    ) -> Result<ReadPersonalStateResult> {
        let mut req = self.client.read_personal_state_request();
        write_read_personal_state_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("readPersonalState", err))?;
        decode_read_personal_state_reply(reply_result!(reply))
    }
    async fn write_personal_state(
        &self,
        params: WritePersonalStateParams,
    ) -> Result<WritePersonalStateResult> {
        let mut req = self.client.write_personal_state_request();
        write_write_personal_state_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("writePersonalState", err))?;
        decode_write_personal_state_reply(reply_result!(reply))
    }
    async fn list_wanted_titles(&self, params: ListWantedTitlesParams) -> Result<WantedTitles> {
        let mut req = self.client.list_wanted_titles_request();
        write_list_wanted_titles_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("listWantedTitles", err))?;
        decode_wanted_titles_reply(reply_result!(reply))
    }
    async fn list_episodes(&self, params: ListEpisodesParams) -> Result<EpisodePage> {
        let mut req = self.client.list_episodes_request();
        write_list_episodes_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| unimplemented_as("listEpisodes", err))?;
        decode_episode_page_reply(reply_result!(reply))
    }
    async fn quality_offers(&self, params: QualityOffersParams) -> Result<QualityOffersResult> {
        let mut req = self.client.quality_offers_request();
        write_quality_offers_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_quality_offers_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn refresh_credentials(
        &self,
        params: RefreshCredentialsParams,
    ) -> Result<RefreshCredentialsResult> {
        let mut req = self.client.refresh_credentials_request();
        write_refresh_credentials_params(req.get().init_params(), &params).map_err(from_capnp)?;
        // A guest built before the method answers `Unimplemented`: it cannot
        // refresh on request, which the keeper treats as unsupported.
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported(
                    "ContentSource.refreshCredentials is not implemented by this guest",
                )
            } else {
                from_capnp(err)
            }
        })?;
        read_refresh_credentials_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn revoke_account(&self, params: RevokeAccountParams) -> Result<()> {
        let mut req = self.client.revoke_account_request();
        write_revoke_account_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(reply_result!(reply))
    }
    async fn health(&self) -> Result<HealthOk> {
        let req = self.client.health_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_health_reply(reply_result!(reply))
    }
    async fn diagnose(&self) -> Result<Vec<String>> {
        let req = self.client.diagnose_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_diagnose_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.lines)
    }
}

/// Cap'n Proto client for [`RemoteLibrary`].
#[derive(Clone)]
pub struct RemoteLibraryClient {
    client: remote_library_capnp::Client,
}

impl RemoteLibraryClient {
    /// Wraps a `RemoteLibrary` capability client (any transport that yields one, including
    /// the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: remote_library_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl RemoteLibrary for RemoteLibraryClient {
    async fn health(&self) -> Result<HealthOk> {
        let req = self.client.health_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_health_reply(reply_result!(reply))
    }
    async fn start(&self) -> Result<()> {
        let req = self.client.start_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(reply_result!(reply))
    }
    async fn stop(&self) -> Result<()> {
        let req = self.client.stop_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(reply_result!(reply))
    }
    async fn diagnose(&self) -> Result<Vec<String>> {
        let req = self.client.diagnose_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_diagnose_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.lines)
    }
    async fn scan_library(&self, params: ScanLibraryParams) -> Result<()> {
        let mut req = self.client.scan_library_request();
        write_scan_library_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(reply_result!(reply))
    }
    async fn sync_listening(&self) -> Result<Vec<ListeningProgress>> {
        let req = self.client.sync_listening_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_sync_listening_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.items)
    }
    async fn poll_events(&self, params: crate::EventPollParams) -> Result<Vec<ExternalUser>> {
        let mut req = self.client.poll_events_request();
        crate::generated::write_event_poll_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_event_poll_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.users)
    }
    async fn ack_events(&self, params: crate::EventAckParams) -> Result<()> {
        let mut req = self.client.ack_events_request();
        crate::generated::write_event_ack_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(reply_result!(reply))
    }
    async fn listening_sessions(
        &self,
        params: crate::ListeningSessionsParams,
    ) -> Result<crate::ListeningSessionsResult> {
        let mut req = self.client.listening_sessions_request();
        crate::generated::write_listening_sessions_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(|err| {
            // A guest built before the method existed keeps no history.
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported(
                    "RemoteLibrary.listeningSessions is not implemented by this guest",
                )
            } else {
                from_capnp(err)
            }
        })?;
        crate::generated::read_listening_sessions_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Cap'n Proto client for [`MetadataProvider`].
#[derive(Clone)]
pub struct MetadataProviderClient {
    /// The guest's `MetadataProvider` capability.
    client: metadata_provider_capnp::Client,
}

impl MetadataProviderClient {
    /// Wraps a `MetadataProvider` capability client (any transport that yields
    /// one, including the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: metadata_provider_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl MetadataProvider for MetadataProviderClient {
    async fn health(&self) -> Result<HealthOk> {
        let req = self.client.health_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_health_reply(reply_result!(reply))
    }
    async fn lookup(&self, params: MetadataLookupParams) -> Result<Vec<MetadataRecord>> {
        let mut req = self.client.lookup_request();
        write_metadata_lookup_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_metadata_records_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.records)
    }
    async fn search(&self, params: MetadataSearchParams) -> Result<Vec<MetadataRecord>> {
        let mut req = self.client.search_request();
        write_metadata_search_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_metadata_records_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.records)
    }
    async fn chapters(&self, params: MetadataChaptersParams) -> Result<MetadataChapters> {
        let mut req = self.client.chapters_request();
        write_metadata_chapters_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_metadata_chapters_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn editions(&self, params: MetadataEditionsParams) -> Result<MetadataEditions> {
        if params.identifiers.len() > crate::MAX_METADATA_EDITION_IDS {
            return Err(PluginError::invalid_params(format!(
                "editions asks about {} identifiers; at most {} are allowed",
                params.identifiers.len(),
                crate::MAX_METADATA_EDITION_IDS
            )));
        }
        let mut req = self.client.editions_request();
        write_metadata_editions_params(req.get().init_params(), &params).map_err(from_capnp)?;
        // A guest built before the method answers `Unimplemented`.
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported(
                    "MetadataProvider.editions is not implemented by this guest",
                )
            } else {
                from_capnp(err)
            }
        })?;
        let reply = decode_metadata_editions_reply(reply_result!(reply))?;
        crate::validate_metadata_editions(&reply, &params)?;
        Ok(reply)
    }
    async fn passages(&self, params: MetadataPassagesParams) -> Result<MetadataPassages> {
        if params.identifiers.is_empty()
            || params.identifiers.len() > crate::MAX_PASSAGE_IDS
            || params.languages.len() > crate::MAX_PASSAGE_LANGUAGES
        {
            return Err(PluginError::invalid_params(format!(
                "passages sends {} identifiers and {} languages; 1 to {} identifiers and at most {} languages are allowed",
                params.identifiers.len(),
                params.languages.len(),
                crate::MAX_PASSAGE_IDS,
                crate::MAX_PASSAGE_LANGUAGES
            )));
        }
        let mut req = self.client.passages_request();
        write_metadata_passages_params(req.get().init_params(), &params).map_err(from_capnp)?;
        // A guest built before the method answers `Unimplemented`.
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported(
                    "MetadataProvider.passages is not implemented by this guest",
                )
            } else {
                from_capnp(err)
            }
        })?;
        let reply = decode_metadata_passages_reply(reply_result!(reply))?;
        crate::validate_metadata_passages(&reply, &params)?;
        Ok(reply)
    }
    async fn person(&self, params: MetadataPersonParams) -> Result<MetadataPerson> {
        crate::validate_metadata_person_params(&params)?;
        let mut req = self.client.person_request();
        write_metadata_person_params(req.get().init_params(), &params).map_err(from_capnp)?;
        // A guest built before the method answers `Unimplemented`.
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported("MetadataProvider.person is not implemented by this guest")
            } else {
                from_capnp(err)
            }
        })?;
        let reply = decode_metadata_person_reply(reply_result!(reply))?;
        crate::validate_metadata_person(&reply, &params)?;
        Ok(reply)
    }
}

/// Cap'n Proto client for [`MetadataFiles`].
///
/// The client checks each request before it leaves
/// ([`crate::check_parse_params`], [`crate::check_render_params`]) and each
/// reply before the caller sees it: a parsed record must pass
/// [`crate::validate_metadata_file_record`] and rendered bytes
/// [`crate::check_rendered`]. A reply that fails is an `internal` error, so
/// a misbehaving dialect never hands the host a record outside the caps.
/// Checks against the dialect's manifest declaration are the caller's
/// ([`crate::check_record_against_dialect`]), since only it knows the
/// manifest.
#[derive(Clone)]
pub struct MetadataFilesClient {
    /// The guest's `MetadataFiles` capability.
    client: metadata_files_capnp::Client,
}

impl MetadataFilesClient {
    /// Wraps a `MetadataFiles` capability client (any transport that yields
    /// one, including the bookclerk-workerd `/invoke` hook).
    ///
    /// # Arguments
    ///
    /// * `client` - The guest's `MetadataFiles` capability.
    ///
    /// # Returns
    ///
    /// The typed client.
    #[must_use]
    pub fn new(client: metadata_files_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl MetadataFiles for MetadataFilesClient {
    async fn health(&self) -> Result<HealthOk> {
        let req = self.client.health_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_health_reply(reply_result!(reply))
    }

    async fn parse(
        &self,
        params: crate::MetadataFileParseParams,
    ) -> Result<crate::MetadataFileParsed> {
        crate::check_parse_params(&params)
            .map_err(|err| PluginError::invalid_params(err.to_string()))?;
        let mut req = self.client.parse_request();
        crate::generated::write_metadata_file_parse_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let parsed = crate::generated::read_metadata_file_parse_reply(reply_result!(reply))
            .map_err(from_capnp)??;
        crate::validate_metadata_file_record(&parsed.record)
            .map_err(|err| PluginError::internal(format!("parse {}: {err}", params.dialect)))?;
        Ok(parsed)
    }

    async fn render(
        &self,
        params: crate::MetadataFileRenderParams,
    ) -> Result<crate::MetadataFileRendered> {
        crate::check_render_params(&params)
            .map_err(|err| PluginError::invalid_params(err.to_string()))?;
        let mut req = self.client.render_request();
        crate::generated::write_metadata_file_render_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let rendered = crate::generated::read_metadata_file_render_reply(reply_result!(reply))
            .map_err(from_capnp)??;
        crate::check_rendered(&rendered)
            .map_err(|err| PluginError::internal(format!("render {}: {err}", params.dialect)))?;
        Ok(rendered)
    }
}

/// Cap'n Proto client for [`Notifier`].
///
/// The client checks each request before it leaves
/// ([`crate::notifications::check_send_params`]) and each
/// `validateDestination` answer before the caller sees it
/// ([`crate::notifications::check_validated`]): a malformed address is an
/// `internal` error. A deliverability report is bounded and cut
/// ([`crate::notifications::check_deliverability_report`]) the same way. A `send` reply comes back as the notifier said it;
/// the caller turns it into an outcome with
/// [`crate::notifications::classify_send_reply`].
#[derive(Clone)]
pub struct NotifierClient {
    /// The guest's `Notifier` capability.
    client: notifier_capnp::Client,
}

impl NotifierClient {
    /// Wraps a `Notifier` capability client (any transport that yields one,
    /// including the bookclerk-workerd `/invoke` hook).
    ///
    /// # Arguments
    ///
    /// * `client` - The guest's `Notifier` capability.
    ///
    /// # Returns
    ///
    /// The typed client.
    #[must_use]
    pub fn new(client: notifier_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl Notifier for NotifierClient {
    async fn health(&self) -> Result<HealthOk> {
        let req = self.client.health_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_health_reply(reply_result!(reply))
    }

    async fn send(&self, params: crate::NotifySendParams) -> Result<crate::NotifySent> {
        crate::notifications::check_send_params(&params)?;
        let mut req = self.client.send_request();
        crate::generated::write_notify_send_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_notify_send_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn validate_destination(
        &self,
        params: crate::NotifyValidateParams,
    ) -> Result<crate::NotifyValidated> {
        crate::notifications::parse_address_document(&params.address_json)?;
        let mut req = self.client.validate_destination_request();
        crate::generated::write_notify_validate_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let validated = crate::generated::read_notify_validate_reply(reply_result!(reply))
            .map_err(from_capnp)??;
        let address = crate::notifications::check_validated(&validated)
            .map_err(|err| PluginError::internal(format!("validateDestination: {err}")))?;
        // Hand back the canonical text, so equal addresses store equal.
        Ok(crate::NotifyValidated {
            address_json: address.to_json(),
            label: validated.label,
        })
    }

    async fn check_deliverability(
        &self,
        params: crate::NotifyDeliverabilityParams,
    ) -> Result<crate::NotifyDeliverabilityReport> {
        crate::notifications::check_message(&params.message)?;
        crate::notifications::check_message_theme(&params.theme)?;
        let mut req = self.client.check_deliverability_request();
        crate::generated::write_notify_deliverability_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let report = crate::generated::read_notify_deliverability_reply(reply_result!(reply))
            .map_err(from_capnp)??;
        crate::notifications::check_deliverability_report(report)
            .map_err(|err| PluginError::internal(format!("checkDeliverability: {err}")))
    }
}

/// Guest-side client for the host `NOTIFY` binding
/// ([`NotificationRaiser`]). Raises are checked before they leave, so a
/// plugin learns of a malformed raise without a round trip; the host
/// checks again.
#[derive(Clone)]
pub struct NotificationRaiserClient {
    /// The host's `NotificationRaiser` capability.
    client: notification_raiser_capnp::Client,
}

impl NotificationRaiserClient {
    /// Wraps a `NotificationRaiser` capability client.
    ///
    /// # Arguments
    ///
    /// * `client` - The host's `NotificationRaiser` capability.
    ///
    /// # Returns
    ///
    /// The typed client.
    #[must_use]
    pub fn new(client: notification_raiser_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl NotificationRaiser for NotificationRaiserClient {
    async fn raise(&self, params: crate::NotifyRaiseParams) -> Result<crate::NotifyRaised> {
        crate::notifications::check_raise_params(&params)?;
        let mut req = self.client.raise_request();
        crate::generated::write_notify_raise_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_notify_raise_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn report(&self, params: crate::NotifyReportParams) -> Result<crate::NotifyReported> {
        crate::notifications::check_report_params(&params)?;
        let mut req = self.client.report_request();
        crate::generated::write_notify_report_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_notify_report_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Cap'n Proto client for [`AiModels`].
///
/// The client checks each listing before the caller sees it
/// ([`crate::ai::check_models`]) and each run before it leaves
/// ([`crate::ai::check_entrypoint_run_params`]): a malformed listing is an
/// `internal` error. A run's reply comes back as the plugin said it; the
/// caller, which knows the model's listing, checks it with
/// [`crate::ai::check_run_output`].
#[derive(Clone)]
pub struct AiModelsClient {
    /// The guest's `AiModels` capability.
    client: ai_models_capnp::Client,
}

impl AiModelsClient {
    /// Wraps an `AiModels` capability client (any transport that yields
    /// one, including the bookclerk-workerd `/invoke` hook).
    ///
    /// # Arguments
    ///
    /// * `client` - The guest's `AiModels` capability.
    ///
    /// # Returns
    ///
    /// The typed client.
    #[must_use]
    pub fn new(client: ai_models_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl AiModels for AiModelsClient {
    async fn health(&self) -> Result<HealthOk> {
        let req = self.client.health_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_health_reply(reply_result!(reply))
    }

    async fn models(&self) -> Result<crate::AiModelList> {
        let req = self.client.models_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let list =
            crate::generated::read_ai_models_reply(reply_result!(reply)).map_err(from_capnp)??;
        crate::ai::check_models(&list)
            .map_err(|err| PluginError::internal(format!("models: {err}")))?;
        Ok(list)
    }

    async fn run(&self, params: crate::AiRunParams) -> Result<crate::AiRunOk> {
        crate::ai::check_entrypoint_run_params(&params)?;
        let mut req = self.client.run_request();
        crate::generated::write_ai_run_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_ai_run_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Guest-side client for the host `AI` binding ([`AiRunner`]). Runs are
/// checked before they leave, so a plugin learns of a malformed run
/// without a round trip; the host checks again.
#[derive(Clone)]
pub struct AiRunnerClient {
    /// The host's `AiRunner` capability.
    client: ai_runner_capnp::Client,
}

impl AiRunnerClient {
    /// Wraps an `AiRunner` capability client.
    ///
    /// # Arguments
    ///
    /// * `client` - The host's `AiRunner` capability.
    ///
    /// # Returns
    ///
    /// The typed client.
    #[must_use]
    pub fn new(client: ai_runner_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl AiRunner for AiRunnerClient {
    async fn run(&self, params: crate::AiRunParams) -> Result<crate::AiRunOk> {
        crate::ai::check_binding_run_params(&params)?;
        let mut req = self.client.run_request();
        crate::generated::write_ai_run_params(req.get().init_params(), &params)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_ai_run_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Cap'n Proto client for [`MediaDownloader`].
///
/// The client checks the guest's reply against the request: exactly one
/// [`DownloadResult`] per requested URL, in order, each naming its URL. Anything
/// else is an `internal` error, so callers can index the reply by request
/// position.
#[derive(Clone)]
pub struct MediaDownloaderClient {
    /// The guest's `MediaDownloader` capability.
    client: media_downloader_capnp::Client,
    /// Stream window for the sink served to the guest.
    window: u32,
}

impl MediaDownloaderClient {
    /// Wraps a `MediaDownloader` capability client (any transport that yields
    /// one, including the bookclerk-workerd `/invoke` hook).
    ///
    /// # Arguments
    ///
    /// * `client` - The guest's `MediaDownloader` capability.
    /// * `window` - Stream window for the host sink, clamped to
    ///   `1..=MAX_STREAM_WINDOW_BYTES`.
    #[must_use]
    pub fn new(client: media_downloader_capnp::Client, window: u32) -> Self {
        Self {
            client,
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
        }
    }

    /// `downloadMedia` with a ready-made sink capability, for transports that
    /// pass the sink by reference rather than serving it here (the
    /// bookclerk-workerd launcher hands the isolate a grant capability).
    ///
    /// # Arguments
    ///
    /// * `params` - URLs and the per-image byte cap.
    /// * `sink` - The `Destination` capability the guest puts bodies into.
    ///
    /// # Returns
    ///
    /// One answer per URL, in request order.
    ///
    /// # Errors
    ///
    /// `invalid_params` when `params` breaks the ABI bounds, the guest's own
    /// error, or `internal` when the reply does not answer the request one
    /// for one.
    pub async fn download_media_with_sink(
        &self,
        params: MediaDownloadParams,
        sink: dest_iface::Client,
    ) -> Result<Vec<DownloadResult>> {
        check_download_request(&params)?;
        let mut req = self.client.download_media_request();
        {
            let mut b = req.get();
            write_media_download_params(b.reborrow().init_params(), &params).map_err(from_capnp)?;
            b.set_sink(sink);
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let images = read_download_results_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|ok| ok.downloads)?;
        check_download_reply(&params, &images)?;
        Ok(images)
    }
}

/// Fails unless `params` is a request the ABI allows: 1 to `MAX_DOWNLOAD_URLS`
/// URLs, a byte cap of 1 to the media's cap ([`crate::max_download_bytes`]),
/// at most one condition per
/// URL with values of at most `MAX_DOWNLOAD_HEADER_BYTES`, and a range, when
/// one is asked for, within the byte cap and without conditions.
///
/// # Errors
///
/// `invalid_params` naming the bound that was broken.
fn check_download_request(params: &MediaDownloadParams) -> Result<()> {
    let urls = params.urls.len();
    if urls == 0 || urls > crate::MAX_DOWNLOAD_URLS as usize {
        return Err(PluginError::invalid_params(format!(
            "downloadMedia takes 1 to {} urls, not {urls}",
            crate::MAX_DOWNLOAD_URLS
        )));
    }
    let cap = crate::max_download_bytes(params.media);
    if params.max_bytes == 0 || params.max_bytes > cap {
        return Err(PluginError::invalid_params(format!(
            "downloadMedia maxBytes must be 1 to {cap}, not {}",
            params.max_bytes
        )));
    }
    if params.conditions.len() > urls {
        return Err(PluginError::invalid_params(format!(
            "downloadMedia takes at most one condition per url, not {} for {urls}",
            params.conditions.len()
        )));
    }
    let cap = crate::MAX_DOWNLOAD_HEADER_BYTES as usize;
    let too_long = params.conditions.iter().any(|condition| {
        [&condition.if_none_match, &condition.if_modified_since]
            .into_iter()
            .flatten()
            .any(|value| value.len() > cap)
    });
    if too_long {
        return Err(PluginError::invalid_params(format!(
            "downloadMedia condition values must be at most {cap} bytes"
        )));
    }
    if params.range_length > 0 {
        let end = params
            .range_start
            .checked_add(u64::from(params.range_length));
        if params.range_length > params.max_bytes || end.is_none() {
            return Err(PluginError::invalid_params(format!(
                "downloadMedia range of {} bytes from {} is over maxBytes {}",
                params.range_length, params.range_start, params.max_bytes
            )));
        }
        if !params.conditions.is_empty() {
            return Err(PluginError::invalid_params(
                "downloadMedia takes a range or conditions, not both",
            ));
        }
    }
    Ok(())
}

/// Fails unless `images` answers the URLs of `params` one for one, in
/// order, no answer is both `stored` and `notModified`, every passed-on
/// header value is at most `MAX_DOWNLOAD_HEADER_BYTES`, and every stored
/// range names a complete body that holds it.
///
/// # Errors
///
/// `internal` when the counts or any URL differ, or an answer breaks the
/// other rules.
fn check_download_reply(params: &MediaDownloadParams, images: &[DownloadResult]) -> Result<()> {
    let urls = &params.urls;
    if images.len() != urls.len() {
        return Err(PluginError::internal(format!(
            "downloadMedia answered {} of {} urls",
            images.len(),
            urls.len()
        )));
    }
    if let Some(index) = urls
        .iter()
        .zip(images)
        .position(|(url, image)| *url != image.url)
    {
        return Err(PluginError::internal(format!(
            "downloadMedia reply {index} names a different url"
        )));
    }
    if let Some(index) = images
        .iter()
        .position(|image| image.stored && image.not_modified)
    {
        return Err(PluginError::internal(format!(
            "downloadMedia reply {index} is both stored and not modified"
        )));
    }
    let cap = crate::MAX_DOWNLOAD_HEADER_BYTES as usize;
    if let Some(index) = images.iter().position(|image| {
        [
            &image.etag,
            &image.last_modified,
            &image.cache_control,
            &image.expires,
            &image.date,
            &image.age,
        ]
        .into_iter()
        .flatten()
        .any(|value| value.len() > cap)
    }) {
        return Err(PluginError::internal(format!(
            "downloadMedia reply {index} carries a header value over {cap} bytes"
        )));
    }
    let end = params
        .range_start
        .saturating_add(u64::from(params.range_length));
    if params.range_length > 0 {
        if let Some(index) = images
            .iter()
            .position(|image| image.stored && image.complete_length.is_none_or(|len| len < end))
        {
            return Err(PluginError::internal(format!(
                "downloadMedia reply {index} stored a range without the length of a body that \
                 holds it"
            )));
        }
    }
    Ok(())
}

#[async_trait::async_trait(?Send)]
impl MediaDownloader for MediaDownloaderClient {
    async fn health(&self) -> Result<HealthOk> {
        let req = self.client.health_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_health_reply(reply_result!(reply))
    }

    async fn download_media(
        &self,
        params: MediaDownloadParams,
        sink: Box<dyn Destination>,
    ) -> Result<Vec<DownloadResult>> {
        let sink = capnp_rpc::new_client(DestinationServer::new(Arc::from(sink), self.window));
        self.download_media_with_sink(params, sink).await
    }
}

/// Cap'n Proto client for [`Oidc`].
#[derive(Clone)]
pub struct OidcClient {
    client: oidc_capnp::Client,
}

impl OidcClient {
    /// Wraps a `Oidc` capability client (any transport that yields one, including
    /// the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: oidc_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl Oidc for OidcClient {
    async fn clients(&self) -> Result<Vec<OidcClientTemplate>> {
        let req = self.client.clients_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply_result!(reply);
        match result.which().map_err(from_capnp)? {
            oidc_clients_reply::Ok(ok) => {
                let ok = ok.map_err(from_capnp)?;
                let list = ok.get_clients().map_err(from_capnp)?;
                let mut out = Vec::new();
                for item in list.iter() {
                    out.push(read_oidc_client_template(item)?);
                }
                Ok(out)
            }
            oidc_clients_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }
    async fn authenticate_user(&self, params: AuthenticateUserParams) -> Result<ExternalUser> {
        let mut req = self.client.authenticate_user_request();
        write_authenticate_user_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_external_user_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Cap'n Proto client for [`PluginCli`].
#[derive(Clone)]
pub struct PluginCliClient {
    client: plugin_cli_capnp::Client,
}

impl PluginCliClient {
    /// Wraps a `PluginCli` capability client (any transport that yields one, including
    /// the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: plugin_cli_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl PluginCli for PluginCliClient {
    async fn describe(&self) -> Result<CliSchema> {
        let req = self.client.describe_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_cli_schema_reply(reply_result!(reply)).map_err(from_capnp)?
    }
    async fn invoke(&self, params: CliInvokeParams) -> Result<CliInvokeResult> {
        let mut req = self.client.invoke_request();
        write_cli_invoke_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_cli_invoke_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Cap'n Proto client for [`EventConsumer`] (host → guest delivery).
#[derive(Clone)]
pub struct EventConsumerClient {
    client: event_consumer_capnp::Client,
}

impl EventConsumerClient {
    /// Wraps a `EventConsumer` capability client (any transport that yields one, including
    /// the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: event_consumer_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl EventConsumer for EventConsumerClient {
    async fn event(&self, batch: Vec<DomainEvent>) -> Result<Vec<EventResult>> {
        if batch.len() > MAX_LIST_PAGE as usize {
            return Err(PluginError::payload_too_large(format!(
                "event batch of {} exceeds {MAX_LIST_PAGE}",
                batch.len()
            )));
        }
        for event in &batch {
            if event.payload.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
                return Err(PluginError::payload_too_large(format!(
                    "domain event payload of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                    event.payload.len()
                )));
            }
            if event.checkpoint_json.len() > MAX_CHECKPOINT_BYTES as usize {
                return Err(PluginError::payload_too_large(format!(
                    "checkpoint of {} bytes exceeds {MAX_CHECKPOINT_BYTES}",
                    event.checkpoint_json.len()
                )));
            }
        }
        let mut req = self.client.event_request();
        {
            let mut list = req
                .get()
                .init_batch()
                .init_events(u32_len(batch.len()).map_err(from_capnp)?);
            for (i, event) in batch.iter().enumerate() {
                write_domain_event(list.reborrow().get(u32_len(i).map_err(from_capnp)?), event);
            }
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply_result!(reply);
        match result.which().map_err(from_capnp)? {
            event_batch_reply::Ok(list) => {
                let list = list.map_err(from_capnp)?;
                if list.len() as usize != batch.len() {
                    return Err(PluginError::internal(format!(
                        "event batch reply has {} results for {} events",
                        list.len(),
                        batch.len()
                    )));
                }
                let mut out = Vec::with_capacity(batch.len());
                for r in list.iter() {
                    out.push(read_event_result(r)?);
                }
                Ok(out)
            }
            event_batch_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }
}

/// Cap'n Proto client for [`JobRunner`] (host → guest job dispatch).
#[derive(Clone)]
pub struct JobRunnerClient {
    client: job_runner_capnp::Client,
    window: u32,
}

impl JobRunnerClient {
    /// Wraps a `JobRunner` capability client with the negotiated stream window.
    #[must_use]
    pub fn new(client: job_runner_capnp::Client, window: u32) -> Self {
        Self {
            client,
            window: window.clamp(1, MAX_STREAM_WINDOW_BYTES),
        }
    }

    /// Runs one job with host-served input / output / progress / cancel
    /// capabilities.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the runner fails.
    pub async fn job(
        &self,
        invocation: &JobInvocation,
        input: Arc<dyn Source>,
        output: Arc<dyn Destination>,
        progress: Arc<dyn ProgressSink>,
        cancel: Arc<dyn Cancellation>,
    ) -> Result<JobOutcome> {
        self.job_with_capabilities(
            invocation,
            capnp_rpc::new_client(SourceServer::new(input, self.window)),
            capnp_rpc::new_client(DestinationServer::new(output, self.window)),
            capnp_rpc::new_client(ProgressServer { inner: progress }),
            capnp_rpc::new_client(CancellationServer { inner: cancel }),
        )
        .await
    }

    /// Runs one job with caller-built `JobController` capability clients.
    ///
    /// Transports that do not host a local vat (the bookclerk-workerd
    /// `/invoke` hook, where each capability is a grant-token descriptor)
    /// build the four clients themselves and reuse the typed envelope here.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the runner fails.
    pub async fn job_with_capabilities(
        &self,
        invocation: &JobInvocation,
        input: source_capnp::Client,
        output: dest_iface::Client,
        progress: progress_sink::Client,
        cancel: cancellation::Client,
    ) -> Result<JobOutcome> {
        let mut req = self.client.job_request();
        {
            let mut c = req.get().init_controller();
            fill_job_invocation(c.reborrow().init_invocation(), invocation).map_err(from_capnp)?;
            c.set_input(input);
            c.set_output(output);
            c.set_progress(progress);
            c.set_cancel(cancel);
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply_result!(reply);
        match result.which().map_err(from_capnp)? {
            handle_reply::Ok(o) => read_job_outcome(o.map_err(from_capnp)?),
            handle_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl JobRunner for JobRunnerClient {
    async fn job(&self, controller: JobController) -> Result<JobOutcome> {
        let JobController {
            invocation,
            input,
            output,
            progress,
            cancel,
        } = controller;
        JobRunnerClient::job(
            self,
            &invocation,
            Arc::from(input),
            Arc::from(output),
            Arc::from(progress),
            Arc::from(cancel),
        )
        .await
    }
}

/// Guest-side client for the host `EVENTS` binding ([`EventPublisher`]).
#[derive(Clone)]
pub struct EventPublisherClient {
    client: event_publisher_capnp::Client,
}

#[async_trait::async_trait(?Send)]
impl EventPublisher for EventPublisherClient {
    async fn publish(&self, event: PluginEvent) -> Result<PublishOk> {
        if event.payload.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
            return Err(PluginError::payload_too_large(format!(
                "event payload of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                event.payload.len()
            )));
        }
        let mut req = self.client.publish_request();
        write_plugin_event(req.get().init_event(), &event).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_publish_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn read(&self, request: EventReadRequest) -> Result<EventReadPage> {
        let mut req = self.client.read_request();
        write_event_read_request(req.get().init_request(), &request).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_event_read_reply(reply_result!(reply))
    }
}

/// Cap'n Proto client for [`ScheduledHandler`] (host → guest cron fire).
#[derive(Clone)]
pub struct ScheduledHandlerClient {
    /// Typed capability.
    client: scheduled_handler_capnp::Client,
}

impl ScheduledHandlerClient {
    /// Wraps a `ScheduledHandler` capability client (any transport that
    /// yields one, including the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: scheduled_handler_capnp::Client) -> Self {
        Self { client }
    }

    /// Delivers one fire with a caller-built cancellation client.
    ///
    /// Transports that do not host a local vat (the bookclerk-workerd
    /// `/invoke` hook, where the probe is a grant-token descriptor) build
    /// the client themselves.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::payload_too_large`] when the cron is longer
    /// than [`crate::MAX_CRON_BYTES`], or the handler's error.
    pub async fn scheduled_with_cancel(
        &self,
        controller: &crate::ScheduledController,
        cancel: cancellation::Client,
    ) -> Result<()> {
        if controller.cron.len() > crate::MAX_CRON_BYTES as usize {
            return Err(PluginError::payload_too_large(format!(
                "cron of {} bytes exceeds {}",
                controller.cron.len(),
                crate::MAX_CRON_BYTES
            )));
        }
        let mut req = self.client.scheduled_request();
        crate::generated::write_scheduled_controller(req.get().init_controller(), controller)
            .map_err(from_capnp)?;
        req.get().set_cancel(cancel);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            empty_reply::Ok(()) => Ok(()),
            empty_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl ScheduledHandler for ScheduledHandlerClient {
    async fn scheduled(
        &self,
        controller: crate::ScheduledController,
        cancel: Box<dyn Cancellation>,
    ) -> Result<()> {
        self.scheduled_with_cancel(
            &controller,
            capnp_rpc::new_client(CancellationServer {
                inner: Arc::from(cancel),
            }),
        )
        .await
    }
}

/// Cap'n Proto client for [`QueueConsumer`] (host → guest delivery).
#[derive(Clone)]
pub struct QueueConsumerClient {
    client: queue_consumer_capnp::Client,
}

impl QueueConsumerClient {
    /// Wraps a `QueueConsumer` capability client (any transport that yields
    /// one, including the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: queue_consumer_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl QueueConsumer for QueueConsumerClient {
    async fn queue(&self, batch: crate::QueueBatch) -> Result<Vec<crate::QueueResult>> {
        if batch.messages.len() > MAX_LIST_PAGE as usize {
            return Err(PluginError::payload_too_large(format!(
                "queue batch of {} exceeds {MAX_LIST_PAGE}",
                batch.messages.len()
            )));
        }
        for message in &batch.messages {
            if message.body.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
                return Err(PluginError::payload_too_large(format!(
                    "queue message body of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                    message.body.len()
                )));
            }
        }
        let expected = batch.messages.len();
        let mut req = self.client.queue_request();
        crate::generated::write_queue_batch(req.get().init_batch(), &batch).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let ok = crate::generated::read_queue_batch_reply(reply_result!(reply))
            .map_err(from_capnp)??;
        if ok.results.len() != expected {
            return Err(PluginError::internal(format!(
                "queue batch returned {} results for {expected} messages",
                ok.results.len()
            )));
        }
        Ok(ok.results)
    }
}

/// Guest-side client for a host KV namespace binding ([`KvNamespace`]).
#[derive(Clone)]
pub struct KvNamespaceClient {
    client: kv_namespace_capnp::Client,
}

impl KvNamespaceClient {
    /// Wraps a `KvNamespace` capability client.
    #[must_use]
    pub fn new(client: kv_namespace_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl KvNamespace for KvNamespaceClient {
    async fn get(&self, key: String) -> Result<crate::KvGetOk> {
        check_kv_key(&key)?;
        let mut req = self.client.get_request();
        req.get().set_key(&key);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_kv_get_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn put(
        &self,
        key: String,
        value: Vec<u8>,
        options: crate::KvPutOptions,
    ) -> Result<crate::KvPutOk> {
        check_kv_key(&key)?;
        check_kv_put(&value, &options)?;
        let mut req = self.client.put_request();
        {
            let mut p = req.get();
            p.set_key(&key);
            p.set_value(&value);
            crate::generated::write_kv_put_options(p.init_options(), &options)
                .map_err(from_capnp)?;
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_kv_put_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn delete(&self, key: String) -> Result<crate::KvDeleteOk> {
        check_kv_key(&key)?;
        let mut req = self.client.delete_request();
        req.get().set_key(&key);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_kv_delete_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn list(&self, options: crate::KvListOptions) -> Result<crate::KvListOk> {
        if options.limit > MAX_LIST_PAGE {
            return Err(PluginError::invalid_params(format!(
                "kv list limit of {} exceeds {MAX_LIST_PAGE}",
                options.limit
            )));
        }
        let mut req = self.client.list_request();
        crate::generated::write_kv_list_options(req.get().init_options(), &options)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_kv_list_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Guest-side client for a host queue producer binding ([`QueueProducer`]).
#[derive(Clone)]
pub struct QueueProducerClient {
    client: queue_producer_capnp::Client,
}

impl QueueProducerClient {
    /// Wraps a `QueueProducer` capability client.
    #[must_use]
    pub fn new(client: queue_producer_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl QueueProducer for QueueProducerClient {
    async fn send(&self, message: crate::QueueSendMessage) -> Result<crate::QueueSendOk> {
        if message.body.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
            return Err(PluginError::payload_too_large(format!(
                "queue message body of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                message.body.len()
            )));
        }
        let mut req = self.client.send_request();
        crate::generated::write_queue_send_message(req.get().init_message(), &message)
            .map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_queue_send_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn send_batch(
        &self,
        messages: Vec<crate::QueueSendMessage>,
        delay_seconds: u32,
    ) -> Result<crate::QueueSendOk> {
        if messages.len() > MAX_LIST_PAGE as usize {
            return Err(PluginError::payload_too_large(format!(
                "queue send batch of {} exceeds {MAX_LIST_PAGE}",
                messages.len()
            )));
        }
        let mut req = self.client.send_batch_request();
        {
            let mut p = req.get();
            p.set_delay_seconds(delay_seconds);
            let mut list = p.init_messages(u32_len(messages.len()).map_err(from_capnp)?);
            for (i, message) in messages.iter().enumerate() {
                if message.body.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
                    return Err(PluginError::payload_too_large(format!(
                        "queue message body of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                        message.body.len()
                    )));
                }
                crate::generated::write_queue_send_message(
                    list.reborrow().get(u32_len(i).map_err(from_capnp)?),
                    message,
                )
                .map_err(from_capnp)?;
            }
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::generated::read_queue_send_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Decodes a standalone `EmptyReply` message the way the host decodes a
/// guest's payload-free reply, for the `abi_decode` fuzz target and its
/// corpus replay.
///
/// # Errors
///
/// Returns the guest's [`PluginError`] for an `err` reply, or a decode
/// failure when the buffer is not a valid unpacked single-segment message.
pub fn decode_empty_reply_bytes(bytes: &[u8]) -> Result<()> {
    let reader = crate::db_rpc::read_unpacked_message_within(bytes, crate::MAX_SCALAR_BYTES)?;
    read_empty(reader.get_root().map_err(from_capnp)?)
}

/// Decodes a standalone `commitTransaction` results message the way the
/// host decodes an adapter's commit answer, for the `abi_decode` fuzz
/// target and its corpus replay.
///
/// # Errors
///
/// The adapter's typed error, `outcome_unknown` for an answer that says
/// nothing legible about the engine (see `read_commit_reply`), or
/// `invalid_params` when the buffer is not a valid unpacked single-segment
/// message (every framing failure, so none reads as an adapter's answer).
pub fn decode_commit_reply_bytes(bytes: &[u8]) -> Result<()> {
    let reader = crate::db_rpc::read_unpacked_message_within(bytes, crate::MAX_SCALAR_BYTES)
        .map_err(|err| match err.code {
            crate::PluginErrorCode::InvalidParams => err,
            _ => PluginError::invalid_params(format!("unreadable commit reply: {}", err.message)),
        })?;
    read_commit_reply(reader.get_root().map_err(commit_read_error)?)
}

/// Decodes a standalone `PluginError` message the way the host decodes a
/// guest's error, for the `abi_decode` fuzz target and its corpus replay.
///
/// # Errors
///
/// Returns a decode failure when the buffer is not a valid unpacked
/// single-segment message; the error itself is the `Ok` value.
pub fn decode_plugin_error_bytes(bytes: &[u8]) -> Result<PluginError> {
    let reader = crate::db_rpc::read_unpacked_message_within(bytes, crate::MAX_SCALAR_BYTES)?;
    Ok(read_error(reader.get_root().map_err(from_capnp)?))
}

/// Decode an empty success/error union.
///
/// Every guest reply without a payload (`RemoteLibrary.start/stop`, event
/// and queue acknowledgements, destination writes, `revokeAccount`) goes
/// through here, on the plugin client and the host adapter session alike.
///
/// # Errors
///
/// Returns the nested [`PluginError`] or a Cap'n Proto read failure.
pub(crate) fn read_empty(result: empty_reply::Reader<'_>) -> Result<()> {
    match result.which().map_err(from_capnp)? {
        empty_reply::Ok(()) => Ok(()),
        empty_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
    }
}

/// Decode an [`EventResult`] union.
///
/// # Errors
///
/// Returns when the union or a nested text field cannot be read.
fn read_event_result(r: event_result_capnp::Reader<'_>) -> Result<EventResult> {
    match r.which().map_err(from_capnp)? {
        event_result_capnp::Ack(_) => Ok(EventResult::Ack),
        event_result_capnp::Retry(ok) => {
            let ok = ok.map_err(from_capnp)?;
            Ok(EventResult::Retry {
                retry_at_unix_ms: ok.get_retry_at_unix_ms(),
                reason: text_of(ok.get_reason().map_err(from_capnp)?),
            })
        }
        event_result_capnp::Reject(ok) => Ok(EventResult::Reject {
            reason: text_of(ok.map_err(from_capnp)?.get_reason().map_err(from_capnp)?),
        }),
        event_result_capnp::DeadLetter(ok) => Ok(EventResult::DeadLetter {
            reason: text_of(ok.map_err(from_capnp)?.get_reason().map_err(from_capnp)?),
        }),
        event_result_capnp::Suspended(ok) => {
            let ok = ok.map_err(from_capnp)?;
            let checkpoint_json = text_of(ok.get_checkpoint_json().map_err(from_capnp)?);
            if checkpoint_json.len() > MAX_CHECKPOINT_BYTES as usize {
                return Err(PluginError::payload_too_large(format!(
                    "checkpoint of {} bytes exceeds {MAX_CHECKPOINT_BYTES}",
                    checkpoint_json.len()
                )));
            }
            Ok(EventResult::Suspended {
                checkpoint_json,
                checkpoint_schema_version: ok.get_checkpoint_schema_version(),
                wake_at_unix_ms: ok.get_wake_at_unix_ms(),
                wake_on_event_type: text_of(ok.get_wake_on_event_type().map_err(from_capnp)?),
                wake_on_filter_json: text_of(ok.get_wake_on_filter_json().map_err(from_capnp)?),
            })
        }
    }
}

/// Cap'n Proto client for [`Database`].
#[derive(Clone)]
pub struct DatabaseClient {
    client: database_capnp::Client,
}

impl DatabaseClient {
    /// Wraps a `Database` capability client (any transport that yields one, including
    /// the bookclerk-workerd `/invoke` hook).
    #[must_use]
    pub fn new(client: database_capnp::Client) -> Self {
        Self { client }
    }
}

/// Public adapter session plus its host-private envelope client.
#[cfg(feature = "host")]
pub struct AdapterSessionHandle {
    /// Typed `capabilities` / `execute` / `close`.
    pub session: Box<dyn AdapterDatabaseSession>,
    /// Host-only typed atomic `execute` of a host envelope (capability cast
    /// on the same session object).
    pub host: crate::host_rpc::HostAdapterDatabaseSessionClient,
}

#[cfg(feature = "host")]
impl DatabaseClient {
    /// Opens a session and its host-private envelope client on one capability.
    ///
    /// # Errors
    ///
    /// Returns when `openSession` fails on the guest.
    pub async fn open_session_handle(&self) -> Result<AdapterSessionHandle> {
        let req = self.client.open_session_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            adapter_session_reply::Ok(sess) => {
                let cap_client = sess.map_err(from_capnp)?;
                Ok(AdapterSessionHandle {
                    session: Box::new(AdapterDatabaseSessionClient {
                        client: cap_client.clone(),
                    }),
                    host: crate::host_rpc::HostAdapterDatabaseSessionClient::from_session_client(
                        cap_client,
                    ),
                })
            }
            adapter_session_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl Database for DatabaseClient {
    async fn open_session(&self) -> Result<Box<dyn AdapterDatabaseSession>> {
        let req = self.client.open_session_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        match result.which().map_err(from_capnp)? {
            adapter_session_reply::Ok(sess) => Ok(Box::new(AdapterDatabaseSessionClient {
                client: sess.map_err(from_capnp)?,
            })),
            adapter_session_reply::Err(err) => Err(read_error(err.map_err(from_capnp)?)),
        }
    }

    async fn drop_unit(&self, unit_ref: &str) -> Result<()> {
        let mut req = self.client.drop_unit_request();
        req.get().set_unit_ref(unit_ref);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        read_empty(result)
    }
}

struct AdapterDatabaseSessionClient {
    client: adapter_database_session_capnp::Client,
}

#[async_trait::async_trait(?Send)]
impl AdapterDatabaseSession for AdapterDatabaseSessionClient {
    async fn capabilities(&self) -> Result<crate::DbCapabilities> {
        let req = self.client.capabilities_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::db_rpc::read_db_capabilities_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn execute(
        &self,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::ExecuteReply> {
        let mut req = self.client.execute_request();
        crate::db_rpc::write_adapter_execute_request(req.get().init_request(), &request)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::db_rpc::read_execute_result_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn execute_streamed(
        &self,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::db_stream::ExecuteStream> {
        let mut req = self.client.execute_streamed_request();
        crate::db_rpc::write_adapter_execute_request(req.get().init_request(), &request)?;
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported(
                    "AdapterDatabaseSession.executeStreamed is not implemented by this adapter",
                )
            } else {
                from_capnp(err)
            }
        })?;
        read_execute_stream_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn close(&self) -> Result<()> {
        let req = self.client.close_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn bootstrap(&self) -> Result<crate::DbBootstrap> {
        let req = self.client.bootstrap_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::db_rpc::read_db_bootstrap_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn export_identity(&self) -> Result<Vec<crate::DbIdentityHighWater>> {
        let req = self.client.export_identity_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::db_rpc::read_identity_export_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn import_identity(&self, rows: &[crate::DbIdentityHighWater]) -> Result<()> {
        let mut req = self.client.import_identity_request();
        {
            let mut list = req.get().init_rows(rows.len() as u32);
            crate::db_rpc::write_identity_list(list.reborrow(), rows);
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn list_user_relations(&self) -> Result<Vec<String>> {
        let req = self.client.list_user_relations_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::db_rpc::read_user_relations_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn prepare_unit_restore(&self) -> Result<()> {
        let req = self.client.prepare_unit_restore_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn drop_user_relations(&self, names: &[String]) -> Result<()> {
        let mut req = self.client.drop_user_relations_request();
        {
            let mut list = req.get().init_names(names.len() as u32);
            for (i, name) in names.iter().enumerate() {
                list.set(i as u32, name);
            }
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn assert_restore_constraints(&self) -> Result<()> {
        let req = self.client.assert_restore_constraints_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn open_read_view(&self) -> Result<crate::DbUnitHandle> {
        let req = self.client.open_read_view_request();
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "openReadView"))?;
        crate::db_rpc::read_unit_handle_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn open_staged_unit(&self) -> Result<crate::DbUnitHandle> {
        let req = self.client.open_staged_unit_request();
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "openStagedUnit"))?;
        crate::db_rpc::read_unit_handle_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn execute_on_handle(
        &self,
        handle: &str,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::ExecuteReply> {
        let mut req = self.client.execute_on_handle_request();
        req.get().set_handle(handle);
        crate::db_rpc::write_adapter_execute_request(req.get().init_request(), &request)?;
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "executeOnHandle"))?;
        crate::db_rpc::read_execute_result_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn export_handle_identity(
        &self,
        handle: &str,
    ) -> Result<Vec<crate::DbIdentityHighWater>> {
        let mut req = self.client.export_handle_identity_request();
        req.get().set_handle(handle);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "exportHandleIdentity"))?;
        crate::db_rpc::read_identity_export_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn import_handle_identity(
        &self,
        handle: &str,
        rows: &[crate::DbIdentityHighWater],
    ) -> Result<()> {
        let mut req = self.client.import_handle_identity_request();
        req.get().set_handle(handle);
        {
            let len = u32::try_from(rows.len())
                .map_err(|_| PluginError::invalid_params("too many identity rows"))?;
            let mut list = req.get().init_rows(len);
            crate::db_rpc::write_identity_list(list.reborrow(), rows);
        }
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "importHandleIdentity"))?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn assert_handle_constraints(&self, handle: &str) -> Result<()> {
        let mut req = self.client.assert_handle_constraints_request();
        req.get().set_handle(handle);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "assertHandleConstraints"))?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn commit_staged_unit(&self, handle: &str) -> Result<crate::StagedUnitCommit> {
        let mut req = self.client.commit_staged_unit_request();
        req.get().set_handle(handle);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "commitStagedUnit"))?;
        crate::db_rpc::read_staged_commit_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn close_handle(&self, handle: &str) -> Result<()> {
        let mut req = self.client.close_handle_request();
        req.get().set_handle(handle);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "closeHandle"))?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn subscribe(
        &self,
        channels: &[crate::SubscriptionChannel],
    ) -> Result<crate::DbSubscriptionId> {
        let count = u32::try_from(channels.len())
            .map_err(|_| PluginError::invalid_params("too many subscription channels"))?;
        let mut req = self.client.subscribe_request();
        {
            let mut list = req.get().init_channels(count);
            for (i, channel) in (0..count).zip(channels) {
                list.set(i, channel.as_str());
            }
        }
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "subscribe"))?;
        crate::db_rpc::read_subscription_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn await_notifications(
        &self,
        subscription: &crate::DbSubscriptionId,
        wait_ms: u32,
    ) -> Result<crate::DbNotifications> {
        let mut req = self.client.await_notifications_request();
        req.get().set_subscription(subscription.as_str());
        req.get().set_wait_ms(wait_ms);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "awaitNotifications"))?;
        crate::db_rpc::read_notifications_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn unsubscribe(&self, subscription: &crate::DbSubscriptionId) -> Result<()> {
        let mut req = self.client.unsubscribe_request();
        req.get().set_subscription(subscription.as_str());
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "unsubscribe"))?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn open_snapshot(&self, options: crate::SnapshotOptions) -> Result<crate::DbUnitHandle> {
        let mut req = self.client.open_snapshot_request();
        req.get().set_lifetime_millis(options.lifetime_ms);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "openSnapshot"))?;
        crate::db_rpc::read_unit_handle_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn begin_transaction(
        &self,
        options: crate::TransactionOptions,
    ) -> Result<crate::DbUnitHandle> {
        let mut req = self.client.begin_transaction_request();
        req.get().set_lifetime_millis(options.lifetime_ms);
        req.get().set_label(&options.label);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "beginTransaction"))?;
        crate::db_rpc::read_unit_handle_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn commit_transaction(&self, handle: &str) -> Result<()> {
        let mut req = self.client.commit_transaction_request();
        req.get().set_handle(handle);
        // Once the request is on its way, a transport failure (the adapter
        // exited, the connection dropped) cannot say whether the engine
        // committed: the outcome is unknown, never "aborted".
        let reply = req.send().promise.await.map_err(commit_transport_error)?;
        let reply = reply.get().map_err(commit_read_error)?;
        read_commit_reply(reply)
    }

    async fn rollback_transaction(&self, handle: &str) -> Result<()> {
        let mut req = self.client.rollback_transaction_request();
        req.get().set_handle(handle);
        let reply = req
            .send()
            .promise
            .await
            .map_err(|err| handle_method_error(err, "rollbackTransaction"))?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }
}

/// Maps a transport failure of `commitTransaction` (sent, no reply) to
/// `outcome_unknown`, except a guest that predates the method, which never
/// received a commit (`unsupported`).
fn commit_transport_error(err: capnp::Error) -> PluginError {
    if err.kind == capnp::ErrorKind::Unimplemented {
        return handle_method_error(err, "commitTransaction");
    }
    PluginError::outcome_unknown(format!(
        "commit was sent but no reply came back ({err}); the transaction may or may not have \
         committed"
    ))
}

/// Decodes a `commitTransaction` reply strictly: only an explicit `ok` is
/// a commit, and only an error with a readable ABI error code is the
/// adapter's typed answer. An absent result, an unreadable union or an
/// error without an ABI code says nothing about the engine, so it is
/// `outcome_unknown` (the caller reconciles from its receipt).
///
/// # Errors
///
/// The adapter's typed error, or `outcome_unknown` as above.
fn read_commit_reply(
    reply: adapter_database_session_capnp::commit_transaction_results::Reader<'_>,
) -> Result<()> {
    if !reply.has_result() {
        return Err(PluginError::outcome_unknown(
            "the commit reply carried no result; the transaction may or may not have committed",
        ));
    }
    let result = reply.get_result().map_err(commit_read_error)?;
    let which = result.which().map_err(|err| {
        PluginError::outcome_unknown(format!(
            "the commit reply's result is not one this host knows ({err}); the transaction may \
             or may not have committed"
        ))
    })?;
    match which {
        empty_reply::Ok(()) => Ok(()),
        empty_reply::Err(err) => {
            let err = err.map_err(commit_read_error)?;
            let code = err.get_code().ok().map(text_of).unwrap_or_default();
            // A code outside the ABI (a driver's own, or one from a newer
            // build) is not an answer either.
            if code.is_empty()
                || crate::PluginErrorCode::from_wire(&code) == crate::PluginErrorCode::Unknown
            {
                return Err(PluginError::outcome_unknown(format!(
                    "the commit reply's error had no ABI code ({code:?}); the transaction may or \
                     may not have committed"
                )));
            }
            Err(read_error(err))
        }
    }
}

/// Maps an unreadable `commitTransaction` reply to `outcome_unknown`: the
/// adapter answered, but not legibly, so whether it committed is unknown.
fn commit_read_error(err: capnp::Error) -> PluginError {
    PluginError::outcome_unknown(format!(
        "the commit reply could not be read ({err}); the transaction may or may not have \
         committed"
    ))
}

/// Maps a transport failure of a unit-handle call, turning a guest that
/// predates the method (`Unimplemented`) into `unsupported`.
fn handle_method_error(err: capnp::Error, method: &str) -> PluginError {
    if err.kind == capnp::ErrorKind::Unimplemented {
        PluginError::unsupported(format!(
            "AdapterDatabaseSession.{method} is not implemented by this adapter"
        ))
    } else {
        from_capnp(err)
    }
}

struct GuestDatabaseClient {
    client: guest_database_capnp::Client,
}

#[async_trait::async_trait(?Send)]
impl GuestDatabase for GuestDatabaseClient {
    async fn execute(&self, request: crate::ExecuteRequest) -> Result<crate::ExecuteReply> {
        let mut req = self.client.execute_request();
        crate::db_rpc::write_execute_request(req.get().init_request(), &request)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::db_rpc::read_execute_result_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn close(&self) -> Result<()> {
        let req = self.client.close_request();
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_empty(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn limits(&self) -> Result<crate::DbCapabilities> {
        let req = self.client.limits_request();
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported("GuestDatabase.limits is not implemented by this host")
            } else {
                from_capnp(err)
            }
        })?;
        crate::db_rpc::read_db_capabilities_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    async fn execute_streamed(
        &self,
        request: crate::ExecuteRequest,
    ) -> Result<crate::db_stream::ExecuteStream> {
        let mut req = self.client.execute_streamed_request();
        crate::db_rpc::write_execute_request(req.get().init_request(), &request)?;
        let reply = req.send().promise.await.map_err(|err| {
            if err.kind == capnp::ErrorKind::Unimplemented {
                PluginError::unsupported(
                    "GuestDatabase.executeStreamed is not implemented by this host",
                )
            } else {
                from_capnp(err)
            }
        })?;
        read_execute_stream_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }
}

/// Serves `plugin` as the bootstrap object on a two-party vat over `reader`/`writer`.
///
/// Must run inside a `tokio::task::LocalSet`.
///
/// # Errors
///
/// Returns a plugin error when the vat fails.
pub async fn serve_plugin<R, W>(
    plugin: Arc<dyn PluginWorker>,
    reader: R,
    writer: W,
    window: u32,
) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin + 'static,
    W: tokio::io::AsyncWrite + Unpin + 'static,
{
    let window = window.clamp(1, MAX_STREAM_WINDOW_BYTES);
    let client: plugin_worker::Client = capnp_rpc::new_client(PluginServer::new(plugin, window));
    let network = twoparty::VatNetwork::new(
        reader.compat(),
        writer.compat_write(),
        rpc_twoparty_capnp::Side::Server,
        Default::default(),
    );
    let rpc_system = RpcSystem::new(Box::new(network), Some(client.client));
    rpc_system
        .await
        .map_err(|err| PluginError::internal(err.to_string()))
}

/// Serves `plugin` on stdin/stdout. Must run on a current-thread runtime + `LocalSet`.
///
/// # Errors
///
/// Returns a plugin error when the vat fails.
pub async fn serve_plugin_stdio(plugin: Arc<dyn PluginWorker>, window: u32) -> Result<()> {
    serve_plugin(plugin, tokio::io::stdin(), tokio::io::stdout(), window).await
}

/// Connects as the client side of a two-party vat.
///
/// Must run inside a `tokio::task::LocalSet`. The returned [`RpcSystem`] must be
/// spawned with `tokio::task::spawn_local`.
pub fn connect_plugin<R, W>(
    reader: R,
    writer: W,
    window: u32,
) -> (PluginClient, RpcSystem<rpc_twoparty_capnp::Side>)
where
    R: tokio::io::AsyncRead + Unpin + 'static,
    W: tokio::io::AsyncWrite + Unpin + 'static,
{
    let network = twoparty::VatNetwork::new(
        reader.compat(),
        writer.compat_write(),
        rpc_twoparty_capnp::Side::Client,
        Default::default(),
    );
    let mut rpc_system = RpcSystem::new(Box::new(network), None);
    let client: plugin_worker::Client = rpc_system.bootstrap(rpc_twoparty_capnp::Side::Server);
    (
        PluginClient::new(client, window.clamp(1, MAX_STREAM_WINDOW_BYTES)),
        rpc_system,
    )
}

#[path = "rpc_origin.rs"]
mod origin_glue;
pub use origin_glue::{IngressClient, NoOrigin, OriginClient};

#[path = "rpc_provisioning.rs"]
mod provisioning_glue;
pub use provisioning_glue::ProvisioningClient;

#[path = "rpc_metrics_datasets.rs"]
mod metrics_datasets_glue;
pub use metrics_datasets_glue::MetricsDatasetClient;

#[path = "rpc_observability.rs"]
mod observability_glue;
pub use observability_glue::ObservabilityDestinationClient;

#[path = "rpc_sockets.rs"]
mod sockets_glue;
pub use sockets_glue::{
    connect_socket_broker, roundtrip_socket_message, serve_socket_broker, SocketCodec,
    SocketHandlerClient, SocketWireMessage, SocketsClient,
};

#[path = "rpc_library.rs"]
mod library_glue;
pub use library_glue::{DiscoverClient, LibraryClient};

#[path = "rpc_activity.rs"]
mod activity_glue;
pub use activity_glue::{
    roundtrip_activity_message, ActivityClient, ActivityCodec, ActivityWireMessage, PatronsClient,
};

#[path = "rpc_webhooks.rs"]
mod webhooks_glue;
pub use webhooks_glue::{
    roundtrip_webhook_message, WebhookCodec, WebhookHandlerClient, WebhookWireMessage,
    WebhooksClient,
};

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]
mod tests {
    use super::*;
    use crate::{
        BindingValues, Bindings, ByteRange, Cancellation, CopyResult, Destination, DomainEvent,
        Entrypoint, Entrypoints, EventConsumer, EventConsumerSpec, EventResult, ExtensibleConfig,
        GuestDatabase, HealthOk, Invocation, JobController, JobInvocation, JobOutcome, JobRunner,
        ListOptions, ListPage, ObjectInfo, ObjectMetadata, Oidc, PluginCapabilities,
        PluginDescribe, PluginWorker, ProgressSink, PutResult, ReadResult, RemoteLibrary,
        ScalarLimits, Source, WriteOptions, FEATURE_SCALAR_LIMITS, FEATURE_STREAMS,
        MAX_CHECKPOINT_BYTES, MAX_EVENT_PAYLOAD_BYTES, MAX_LIST_PAGE, MAX_PLUGIN_MIGRATION_OPS,
        MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES, MAX_PLUGIN_MIGRATION_TOTAL_OPS, MAX_SCALAR_BYTES,
        PRODUCT_API_VERSION,
    };
    use crate::{
        ExecuteRequest, PluginError, PluginErrorCode, PluginMigration, PluginMigrationOp, Result,
    };
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;
    use tokio::io::duplex;

    #[test]
    fn describe_round_trips_declared_catalog_capabilities() {
        let declared = PluginDescribe {
            id: "store".into(),
            catalog: crate::CatalogCapabilities {
                detail_by_isbn: true,
                price_by_isbn: true,
                price_by_asin: false,
                detail_by_product_id: true,
                quality_offers: true,
                series_listing: true,
                contributor_listing: false,
                related_listing: true,
                feeds: true,
                personal_reads: crate::PersonalFields {
                    position: true,
                    finished: true,
                    ratings: true,
                    review: false,
                    reading_status: true,
                    reading_dates: false,
                },
                personal_writes: crate::PersonalFields {
                    position: false,
                    finished: true,
                    ratings: true,
                    review: true,
                    reading_status: false,
                    reading_dates: true,
                },
                personal_match: crate::PersonalMatch::Identifiers,
                rating_scale: crate::RatingScale {
                    kind: crate::RatingScaleKind::Thumbs,
                    steps: 3,
                    dimensions: true,
                },
                wanted_titles: true,
                open_titles: true,
                store_records: true,
                episode_listing: true,
                show_addresses: true,
            },
            ..PluginDescribe::default()
        };
        let mut message = capnp::message::Builder::new_default();
        fill_describe(
            message.init_root::<plugin_describe::Builder<'_>>(),
            &declared,
        )
        .expect("encode describe");
        let back = read_describe(
            message
                .get_root_as_reader::<plugin_describe::Reader<'_>>()
                .expect("describe root"),
        )
        .expect("decode describe");
        assert!(back.catalog.detail_by_isbn);
        assert!(back.catalog.price_by_isbn);
        assert!(!back.catalog.price_by_asin);
        assert!(back.catalog.detail_by_product_id);
        assert!(back.catalog.quality_offers);
        assert!(back.catalog.series_listing);
        assert!(!back.catalog.contributor_listing);
        assert!(back.catalog.feeds);
        assert!(back.catalog.related_listing);
        assert_eq!(back, declared);

        // A guest that never sets the struct declares nothing.
        let mut bare = capnp::message::Builder::new_default();
        bare.init_root::<plugin_describe::Builder<'_>>()
            .set_id("store");
        let back = read_describe(
            bare.get_root_as_reader::<plugin_describe::Reader<'_>>()
                .expect("describe root"),
        )
        .expect("decode bare describe");
        assert!(!back.catalog.detail_by_isbn);
        assert!(!back.catalog.detail_by_product_id);
        assert!(!back.catalog.quality_offers);
        assert!(!back.catalog.series_listing);
        assert_eq!(back.catalog.personal_match, crate::PersonalMatch::Products);
        assert_eq!(
            back.catalog.rating_scale.kind,
            crate::RatingScaleKind::WholeStars
        );
    }

    struct MemDest {
        store: Mutex<HashMap<String, Vec<u8>>>,
    }

    #[async_trait::async_trait(?Send)]
    impl Destination for MemDest {
        async fn head(&self, key: &str) -> Result<Option<ObjectMetadata>> {
            if key == "internal-msg" {
                return Err(PluginError::internal("object not_found in cache"));
            }
            if key == "unknown-code" {
                return Err(PluginError::from_wire("future_retry_policy", "try later"));
            }
            let store = self.store.lock().expect("lock");
            Ok(store.get(key).map(|v| ObjectMetadata {
                key: key.into(),
                size: v.len() as u64,
                ..Default::default()
            }))
        }

        async fn list(&self, _options: ListOptions) -> Result<ListPage> {
            Ok(ListPage {
                objects: (0..MAX_LIST_PAGE + 2)
                    .map(|i| ObjectInfo {
                        key: format!("k{i}"),
                        size: 1,
                        ..Default::default()
                    })
                    .collect(),
                ..ListPage::default()
            })
        }

        async fn get(&self, key: &str, _range: Option<ByteRange>) -> Result<ReadResult> {
            if key == "fail-mid" {
                return Ok(ReadResult {
                    meta: ObjectMetadata {
                        key: key.into(),
                        size: 100,
                        ..Default::default()
                    },
                    body: Box::pin(FailAfter { remain: 8 }),
                });
            }
            let store = self.store.lock().expect("lock");
            let data = store
                .get(key)
                .cloned()
                .ok_or_else(|| PluginError::not_found(format!("missing {key}")))?;
            let size = data.len() as u64;
            Ok(ReadResult {
                meta: ObjectMetadata {
                    key: key.into(),
                    size,
                    ..Default::default()
                },
                body: Box::pin(std::io::Cursor::new(data)),
            })
        }

        async fn put(
            &self,
            key: &str,
            mut body: Pin<Box<dyn AsyncRead + Send>>,
            options: WriteOptions,
        ) -> Result<PutResult> {
            let mut buf = Vec::new();
            body.read_to_end(&mut buf)
                .await
                .map_err(|err| PluginError::internal(err.to_string()))?;
            if let Some(len) = options.content_length {
                if buf.len() as u64 != len {
                    return Err(PluginError::invalid_params(format!(
                        "content-length {len} got {}",
                        buf.len()
                    )));
                }
            }
            let n = buf.len() as u64;
            self.store.lock().expect("lock").insert(key.into(), buf);
            Ok(PutResult {
                key: key.into(),
                bytes_written: n,
                ..Default::default()
            })
        }

        async fn copy(&self, _from: &str, _to: &str) -> Result<CopyResult> {
            Err(PluginError::unsupported("copy"))
        }

        async fn delete(&self, key: &str) -> Result<()> {
            self.store.lock().expect("lock").remove(key);
            Ok(())
        }

        async fn delete_if_match(&self, key: &str, etag: &str) -> Result<()> {
            let mut store = self.store.lock().expect("lock");
            if store.get(key).map(Vec::as_slice) != Some(etag.as_bytes()) {
                return Err(PluginError::conflict("source version changed"));
            }
            store.remove(key);
            Ok(())
        }
    }

    #[tokio::test]
    async fn conditional_delete_round_trips_identity_and_errors() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let object = Arc::new(MemDest {
                    store: Mutex::new(HashMap::from([("drop".into(), b"v2".to_vec())])),
                });
                let serve = |dest: Arc<dyn Destination>| {
                    DestinationClient::new(
                        capnp_rpc::new_client(DestinationServer::new(dest, 32)),
                        32,
                    )
                };
                let client = serve(object.clone());
                for (key, etag, code) in [
                    ("", "v2", crate::PluginErrorCode::InvalidParams),
                    ("drop", "", crate::PluginErrorCode::InvalidParams),
                    ("drop", "v1", crate::PluginErrorCode::Conflict),
                ] {
                    assert_eq!(
                        client.delete_if_match(key, etag).await.unwrap_err().code,
                        code
                    );
                }
                let old_guest = serve(Arc::new(DestClone(object.clone())));
                assert_eq!(
                    old_guest
                        .delete_if_match("drop", "v2")
                        .await
                        .unwrap_err()
                        .code,
                    crate::PluginErrorCode::Unsupported
                );
                assert!(client.head("drop").await.unwrap().is_some());
                client.delete_if_match("drop", "v2").await.unwrap();
                assert!(client.head("drop").await.unwrap().is_none());
            })
            .await;
    }

    struct FailAfter {
        remain: usize,
    }

    impl AsyncRead for FailAfter {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if self.remain == 0 {
                return Poll::Ready(Err(std::io::Error::other("source exploded")));
            }
            let n = self.remain.min(buf.remaining()).min(4);
            buf.put_slice(&vec![1u8; n]);
            self.remain -= n;
            Poll::Ready(Ok(()))
        }
    }

    struct TestPlugin {
        dest: Arc<MemDest>,
        migrations: Option<Vec<PluginMigration>>,
    }

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for TestPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "native_test".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![
                        Entrypoint::Storage,
                        Entrypoint::Oidc,
                        Entrypoint::Metadata,
                        Entrypoint::MediaDownload,
                        Entrypoint::MetadataFiles,
                    ],
                    ..PluginCapabilities::default()
                },
                display_name: None,
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into(), FEATURE_STREAMS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
            Ok(Entrypoints {
                storage: Some(Box::new(DestClone(Arc::clone(&self.dest)))),
                oidc: Some(Box::new(TestOidc)),
                metadata: Some(Box::new(TestMetadata)),
                media_download: Some(Box::new(TestCovers)),
                metadata_files: Some(Box::new(TestFiles)),
                ..Entrypoints::default()
            })
        }

        async fn database_migrations(&self, binding: &str) -> Result<Vec<PluginMigration>> {
            if let Some(migrations) = &self.migrations {
                return Ok(migrations.clone());
            }
            if binding != "DB" {
                return Ok(Vec::new());
            }
            Ok(vec![PluginMigration {
                id: "create-notes".into(),
                operations: vec![PluginMigrationOp::Schema(
                    "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)"
                        .into(),
                )],
            }])
        }
    }

    struct TestOidc;

    #[async_trait::async_trait(?Send)]
    impl Oidc for TestOidc {
        async fn clients(&self) -> Result<Vec<OidcClientTemplate>> {
            Ok(vec![OidcClientTemplate {
                client_id: "abs".into(),
                display_name: "Audiobookshelf".into(),
                callback_path: "/auth/openid/callback".into(),
                public_client: true,
                default_scopes: vec!["openid".into(), "profile".into()],
                issue_refresh_token: true,
                origin_config_key: "integrations.audiobookshelf.base_url".into(),
            }])
        }
    }

    /// Metadata provider that answers one ISBN, one title and one ASIN.
    struct TestMetadata;

    #[async_trait::async_trait(?Send)]
    impl MetadataProvider for TestMetadata {
        async fn lookup(&self, params: MetadataLookupParams) -> Result<Vec<MetadataRecord>> {
            if params.identifiers.is_empty() {
                return Err(PluginError::invalid_params("identifiers must not be empty"));
            }
            Ok(params
                .identifiers
                .iter()
                .filter(|id| id.scheme == crate::IdentifierScheme::Isbn)
                .take(
                    params
                        .limit
                        .map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX)),
                )
                .map(|id| MetadataRecord {
                    title: "Dune".into(),
                    media_kind: crate::MediaKind::Print,
                    identifiers: vec![id.clone()],
                    credits: vec![crate::Credit {
                        name: "Frank Herbert".into(),
                        ..crate::Credit::default()
                    }],
                    ..MetadataRecord::default()
                })
                .collect())
        }

        async fn search(&self, params: MetadataSearchParams) -> Result<Vec<MetadataRecord>> {
            Ok(vec![MetadataRecord {
                title: format!("{} / {}", params.title, params.author.unwrap_or_default()),
                language: params.language,
                url: params.marketplace,
                length_minutes: params.limit,
                ..MetadataRecord::default()
            }])
        }

        async fn chapters(&self, params: MetadataChaptersParams) -> Result<MetadataChapters> {
            let known = params.identifiers.iter().any(|id| id.value == "B002V1OF70");
            Ok(MetadataChapters {
                found: known,
                chapters: if known {
                    vec![crate::MetadataChapter {
                        title: format!(
                            "Opening Credits ({})",
                            params.marketplace.unwrap_or_default()
                        ),
                        start_ms: 0,
                        length_ms: Some(2_000),
                        depth: 0,
                    }]
                } else {
                    Vec::new()
                },
                accurate: known,
                ..MetadataChapters::default()
            })
        }
    }

    struct CaptureDbPlugin {
        seen: Mutex<Option<BindingValues>>,
    }

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for CaptureDbPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "db_ctx".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![Entrypoint::DatabaseAdapter],
                    ..PluginCapabilities::default()
                },
                display_name: None,
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(&self, _invocation: Invocation, bindings: Bindings) -> Result<Entrypoints> {
            *self.seen.lock().expect("seen") = Some(bindings.values());
            Err(PluginError::unsupported("database"))
        }
    }

    struct DestClone(Arc<MemDest>);

    #[async_trait::async_trait(?Send)]
    impl Destination for DestClone {
        async fn head(&self, key: &str) -> Result<Option<ObjectMetadata>> {
            self.0.head(key).await
        }
        async fn list(&self, options: ListOptions) -> Result<ListPage> {
            self.0.list(options).await
        }
        async fn get(&self, key: &str, range: Option<ByteRange>) -> Result<ReadResult> {
            self.0.get(key, range).await
        }
        async fn put(
            &self,
            key: &str,
            body: Pin<Box<dyn AsyncRead + Send>>,
            options: WriteOptions,
        ) -> Result<PutResult> {
            self.0.put(key, body, options).await
        }
        async fn copy(&self, from: &str, to: &str) -> Result<CopyResult> {
            self.0.copy(from, to).await
        }
        async fn delete(&self, key: &str) -> Result<()> {
            self.0.delete(key).await
        }
    }

    #[async_trait::async_trait(?Send)]
    impl Source for DestClone {
        async fn open(&self, key: &str) -> Result<ReadResult> {
            Destination::get(&*self.0, key, None).await
        }
    }

    struct TestCancel(Arc<AtomicBool>);

    #[async_trait::async_trait(?Send)]
    impl Cancellation for TestCancel {
        async fn poll(&self) -> Result<bool> {
            Ok(self.0.load(Ordering::SeqCst))
        }
    }

    struct NoopProgress;

    #[async_trait::async_trait(?Send)]
    impl ProgressSink for NoopProgress {
        async fn report(&self, _percent: f32, _message: &str) -> Result<()> {
            Ok(())
        }
    }

    struct GuestDbProbe;

    #[async_trait::async_trait(?Send)]
    impl GuestDatabase for GuestDbProbe {
        async fn execute(&self, _request: ExecuteRequest) -> Result<crate::ExecuteReply> {
            Err(PluginError::unsupported("execute"))
        }

        async fn limits(&self) -> Result<crate::DbCapabilities> {
            Ok(crate::DbCapabilities {
                max_request_bytes: 4096,
                ..crate::DbCapabilities::advertised_sqlite()
            })
        }

        async fn execute_streamed(
            &self,
            request: ExecuteRequest,
        ) -> Result<crate::db_stream::ExecuteStream> {
            streamed_probe_reply(&request.operation_id)
        }
    }

    /// Rows of `n` wide cells, enough past `n == 64` to leave one scalar
    /// behind and travel as a `ByteSource`.
    fn wide_rows(n: usize) -> Vec<crate::DbRow> {
        (0..n)
            .map(|i| crate::DbRow {
                values: vec![
                    crate::DbValue::Int64(i as i64),
                    crate::DbValue::Text("x".repeat(8_000)),
                ],
            })
            .collect()
    }

    /// The reply a streamed probe answers, selected by the operation id:
    /// `stream-fail` is the adapter's error, `stream-big` leaves one scalar
    /// behind, anything else is one small row.
    fn streamed_probe_reply(operation_id: &str) -> Result<crate::db_stream::ExecuteStream> {
        if operation_id == "stream-fail" {
            return Err(PluginError::conflict("probe refused the batch"));
        }
        let rows = wide_rows(if operation_id == "stream-big" { 64 } else { 1 });
        let columns = vec![
            crate::DbColumn {
                name: "id".into(),
                db_type: crate::DbType::Int64,
            },
            crate::DbColumn {
                name: "body".into(),
                db_type: crate::DbType::Text,
            },
        ];
        let statement =
            crate::StatementResult::from_rows(columns, rows).map_err(PluginError::internal)?;
        crate::db_stream::ExecuteStream::from_reply(&crate::ExecuteReply {
            operation_id: operation_id.to_string(),
            statements: vec![statement],
            timing: crate::DbTiming::default(),
        })
    }

    /// A one-statement typed request with `operation_id`.
    fn streamed_probe_request(operation_id: &str) -> ExecuteRequest {
        ExecuteRequest {
            operation_id: operation_id.into(),
            request_hash: String::new(),
            statements: vec![crate::TypedDbStatement {
                sql: "SELECT id, body FROM probe".into(),
                parameters: vec![],
                kind: crate::DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: crate::DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        }
    }

    /// Drives `GuestDatabase.executeStreamed` across the vat for the inline,
    /// streamed and failing probe replies.
    async fn assert_streamed_probe_round_trips(named: &dyn GuestDatabase) -> Result<()> {
        let limits = crate::db_stream::ExecuteStreamLimits::from_capabilities(
            &crate::DbCapabilities::advertised_sqlite(),
        );
        let small = named
            .execute_streamed(streamed_probe_request("stream-ok"))
            .await?
            .collect(limits)
            .await?;
        if small.operation_id != "stream-ok" || small.statements[0].rows.len() != 1 {
            return Err(PluginError::internal(format!(
                "inline streamed reply did not round-trip: {small:?}"
            )));
        }
        let big = named
            .execute_streamed(streamed_probe_request("stream-big"))
            .await?
            .collect(limits)
            .await?;
        if big.statements[0].rows.len() != 64 {
            return Err(PluginError::internal(format!(
                "streamed reply past one scalar did not round-trip: {} rows",
                big.statements[0].rows.len()
            )));
        }
        match named
            .execute_streamed(streamed_probe_request("stream-fail"))
            .await
        {
            Err(err) if err.code == PluginErrorCode::Conflict => Ok(()),
            Err(err) => Err(PluginError::internal(format!(
                "adapter error changed code across the vat: {err}"
            ))),
            Ok(_) => Err(PluginError::internal(
                "a failing streamed batch must not answer frames",
            )),
        }
    }

    /// Job runner that receives the `DB` binding taken from `open` bindings.
    struct DbProbeHandler {
        db: Mutex<Option<Box<dyn GuestDatabase>>>,
    }

    #[async_trait::async_trait(?Send)]
    impl JobRunner for DbProbeHandler {
        async fn job(&self, _controller: JobController) -> Result<JobOutcome> {
            let Some(named) = self.db.lock().expect("db").take() else {
                return Err(PluginError::internal("named database binding missing"));
            };
            // `limits` crosses the vat as a typed `DbCapabilitiesReply`.
            let caps = named.limits().await?;
            if caps.max_request_bytes != 4096 {
                return Err(PluginError::internal(format!(
                    "limits did not round-trip: {}",
                    caps.max_request_bytes
                )));
            }
            // `executeStreamed` crosses the vat as an `ExecuteStreamReply`
            // (inline, `ByteSource`, or the adapter's error).
            assert_streamed_probe_round_trips(named.as_ref()).await?;
            named.close().await?;
            Ok(JobOutcome::Completed {
                message: "named-database-injected".into(),
                bytes_copied: 0,
            })
        }
    }

    struct DbProbePlugin {
        dest: Arc<MemDest>,
    }

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for DbProbePlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "db_probe".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![Entrypoint::Storage],
                    ..PluginCapabilities::default()
                },
                display_name: None,
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into(), FEATURE_STREAMS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(
            &self,
            invocation: Invocation,
            mut bindings: Bindings,
        ) -> Result<Entrypoints> {
            if invocation.id != "probe" {
                return Err(PluginError::internal("invocation id not forwarded"));
            }
            let Some(named) = bindings.take_named_database("DB") else {
                return Err(PluginError::internal("named database binding missing"));
            };
            if bindings.take_named_database("OTHER").is_some() {
                return Err(PluginError::internal("unexpected extra binding"));
            }
            if bindings.events.is_some() {
                return Err(PluginError::internal(
                    "EVENTS must be null when not granted",
                ));
            }
            Ok(Entrypoints {
                storage: Some(Box::new(DestClone(Arc::clone(&self.dest)))),
                job_runner: Some(Box::new(DbProbeHandler {
                    db: Mutex::new(Some(named)),
                })),
                ..Entrypoints::default()
            })
        }
    }

    /// Database adapter whose session answers `executeStreamed` with the
    /// probe replies, so the host side of the adapter vat is exercised.
    struct StreamingAdapterPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for StreamingAdapterPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "streaming_adapter".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![Entrypoint::DatabaseAdapter],
                    ..PluginCapabilities::default()
                },
                display_name: None,
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
            Ok(Entrypoints {
                database_adapter: Some(Box::new(StreamingAdapter)),
                ..Entrypoints::default()
            })
        }
    }

    struct StreamingAdapter;

    #[async_trait::async_trait(?Send)]
    impl crate::Database for StreamingAdapter {
        async fn open_session(&self) -> Result<Box<dyn crate::AdapterDatabaseSession>> {
            Ok(Box::new(StreamingSession))
        }
    }

    struct StreamingSession;

    #[async_trait::async_trait(?Send)]
    impl crate::AdapterDatabaseSession for StreamingSession {
        async fn capabilities(&self) -> Result<crate::DbCapabilities> {
            Ok(crate::DbCapabilities::advertised_sqlite())
        }

        async fn execute(
            &self,
            _request: crate::host_envelope::AdapterExecuteRequest,
        ) -> Result<crate::ExecuteReply> {
            Err(PluginError::unsupported("execute"))
        }

        async fn execute_streamed(
            &self,
            request: crate::host_envelope::AdapterExecuteRequest,
        ) -> Result<crate::db_stream::ExecuteStream> {
            streamed_probe_reply(&request.request.operation_id)
        }
    }

    /// Adapter that keeps the trait's default `executeStreamed`.
    struct InlineOnlyAdapterPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for InlineOnlyAdapterPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            StreamingAdapterPlugin.describe().await
        }

        async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
            Ok(Entrypoints {
                database_adapter: Some(Box::new(InlineOnlyAdapter)),
                ..Entrypoints::default()
            })
        }
    }

    struct InlineOnlyAdapter;

    #[async_trait::async_trait(?Send)]
    impl crate::Database for InlineOnlyAdapter {
        async fn open_session(&self) -> Result<Box<dyn crate::AdapterDatabaseSession>> {
            Ok(Box::new(InlineOnlySession))
        }
    }

    struct InlineOnlySession;

    #[async_trait::async_trait(?Send)]
    impl crate::AdapterDatabaseSession for InlineOnlySession {
        async fn capabilities(&self) -> Result<crate::DbCapabilities> {
            Ok(crate::DbCapabilities::advertised_sqlite())
        }

        async fn execute(
            &self,
            _request: crate::host_envelope::AdapterExecuteRequest,
        ) -> Result<crate::ExecuteReply> {
            Err(PluginError::unsupported("execute"))
        }
    }

    /// Adapter whose session serves the unit-handle methods.
    struct HandleAdapterPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for HandleAdapterPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            StreamingAdapterPlugin.describe().await
        }

        async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
            Ok(Entrypoints {
                database_adapter: Some(Box::new(HandleAdapter)),
                ..Entrypoints::default()
            })
        }
    }

    struct HandleAdapter;

    #[async_trait::async_trait(?Send)]
    impl crate::Database for HandleAdapter {
        async fn open_session(&self) -> Result<Box<dyn crate::AdapterDatabaseSession>> {
            Ok(Box::new(HandleSession))
        }
    }

    /// Answers every handle call for the id `h`; any other id is unknown.
    struct HandleSession;

    impl HandleSession {
        fn known(handle: &str) -> Result<()> {
            if handle == "h" {
                Ok(())
            } else {
                Err(PluginError::not_found(format!("unknown handle `{handle}`")))
            }
        }
    }

    #[async_trait::async_trait(?Send)]
    impl crate::AdapterDatabaseSession for HandleSession {
        async fn capabilities(&self) -> Result<crate::DbCapabilities> {
            Ok(crate::DbCapabilities::advertised_sqlite())
        }

        async fn execute(
            &self,
            _request: crate::host_envelope::AdapterExecuteRequest,
        ) -> Result<crate::ExecuteReply> {
            Err(PluginError::unsupported("execute"))
        }

        async fn open_read_view(&self) -> Result<crate::DbUnitHandle> {
            Ok(crate::DbUnitHandle {
                id: "h".into(),
                replaces_in_place: false,
            })
        }

        async fn open_staged_unit(&self) -> Result<crate::DbUnitHandle> {
            Ok(crate::DbUnitHandle {
                id: "h".into(),
                replaces_in_place: true,
            })
        }

        async fn execute_on_handle(
            &self,
            handle: &str,
            request: crate::host_envelope::AdapterExecuteRequest,
        ) -> Result<crate::ExecuteReply> {
            Self::known(handle)?;
            // Echo the commit notices into the operation id so the test
            // sees what crossed the vat.
            let mut operation_id = request.request.operation_id;
            for notice in &request.commit_notices {
                operation_id.push_str(&format!(
                    " {}{:?}",
                    notice.channel.as_str(),
                    notice.statements
                ));
            }
            Ok(crate::ExecuteReply {
                operation_id,
                statements: Vec::new(),
                timing: crate::DbTiming::default(),
            })
        }

        async fn export_handle_identity(
            &self,
            handle: &str,
        ) -> Result<Vec<crate::DbIdentityHighWater>> {
            Self::known(handle)?;
            Ok(vec![crate::DbIdentityHighWater {
                table: "t".into(),
                last: 7,
            }])
        }

        async fn import_handle_identity(
            &self,
            handle: &str,
            rows: &[crate::DbIdentityHighWater],
        ) -> Result<()> {
            Self::known(handle)?;
            if rows.len() == 1 && rows[0].last == 7 {
                Ok(())
            } else {
                Err(PluginError::invalid_params("unexpected identity rows"))
            }
        }

        async fn assert_handle_constraints(&self, handle: &str) -> Result<()> {
            Self::known(handle)?;
            Err(PluginError::conflict("child has a dangling parent"))
        }

        async fn commit_staged_unit(&self, handle: &str) -> Result<crate::StagedUnitCommit> {
            Self::known(handle)?;
            Ok(crate::StagedUnitCommit {
                unit_ref: "unit-2".into(),
            })
        }

        async fn close_handle(&self, handle: &str) -> Result<()> {
            Self::known(handle)
        }

        async fn open_snapshot(
            &self,
            options: crate::SnapshotOptions,
        ) -> Result<crate::DbUnitHandle> {
            if options.lifetime_ms > crate::HOST_MAX_SNAPSHOT_MILLIS {
                return Err(PluginError::invalid_params("snapshot lifetime too long"));
            }
            Ok(crate::DbUnitHandle {
                id: "h".into(),
                replaces_in_place: false,
            })
        }

        async fn begin_transaction(
            &self,
            options: crate::TransactionOptions,
        ) -> Result<crate::DbUnitHandle> {
            if options.label == "busy" {
                return Err(PluginError::transaction_aborted("writer busy"));
            }
            Ok(crate::DbUnitHandle {
                id: format!("h{}", options.lifetime_ms)
                    .trim_end_matches('0')
                    .to_string(),
                replaces_in_place: false,
            })
        }

        async fn commit_transaction(&self, handle: &str) -> Result<()> {
            match handle {
                "lost" => Err(PluginError::outcome_unknown("reply lost")),
                "skew" => Err(PluginError::transaction_aborted("serialization failure")),
                "nocode" => Err(PluginError::from_wire("", "an error with no code")),
                other => Self::known(other),
            }
        }

        async fn rollback_transaction(&self, _handle: &str) -> Result<()> {
            // Rolling back an unknown, expired or closed transaction
            // succeeds: there is nothing left to undo.
            Ok(())
        }

        async fn subscribe(
            &self,
            channels: &[crate::SubscriptionChannel],
        ) -> Result<crate::DbSubscriptionId> {
            Ok(crate::DbSubscriptionId(format!("s{}", channels.len())))
        }

        async fn await_notifications(
            &self,
            subscription: &crate::DbSubscriptionId,
            wait_ms: u32,
        ) -> Result<crate::DbNotifications> {
            if subscription.as_str() != "s1" {
                return Err(PluginError::not_found("unknown subscription"));
            }
            Ok(crate::DbNotifications {
                channels: vec![crate::SubscriptionChannel::parse("bookclerk_jobs")?],
                resynced: wait_ms == crate::db_notify::MAX_NOTIFICATION_WAIT_MS,
            })
        }

        async fn unsubscribe(&self, subscription: &crate::DbSubscriptionId) -> Result<()> {
            if subscription.as_str() == "s1" {
                Ok(())
            } else {
                Err(PluginError::internal("could not release"))
            }
        }
    }

    /// The subscription methods and an execute request's commit notices
    /// cross the vat with their arguments and replies; the server refuses
    /// a channel list past its bound, a repeated channel and a notice that
    /// names a statement the request lacks; an adapter that keeps the
    /// defaults answers `unsupported` (and `unsubscribe` succeeds); an
    /// adapter built before the methods existed answers `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn subscription_methods_round_trip_over_the_vat() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let jobs = crate::SubscriptionChannel::parse("bookclerk_jobs").expect("channel");
                let session = open_adapter_session(Arc::new(HandleAdapterPlugin)).await;
                let id = session
                    .subscribe(std::slice::from_ref(&jobs))
                    .await
                    .expect("subscribe");
                assert_eq!(id.as_str(), "s1");
                let heard = session
                    .await_notifications(&id, u32::MAX)
                    .await
                    .expect("notifications");
                assert_eq!(heard.channels, vec![jobs.clone()]);
                assert!(heard.resynced, "the wait is capped at the maximum");
                let quick = session.await_notifications(&id, 5).await.expect("quick");
                assert!(!quick.resynced);
                let unknown = crate::DbSubscriptionId("nope".into());
                assert_eq!(
                    session
                        .await_notifications(&unknown, 5)
                        .await
                        .expect_err("unknown")
                        .code,
                    PluginErrorCode::NotFound
                );
                session.unsubscribe(&id).await.expect("unsubscribe");
                assert_eq!(
                    session.unsubscribe(&unknown).await.expect_err("fails").code,
                    PluginErrorCode::Internal
                );

                let too_many: Vec<_> = (0..=crate::db_notify::MAX_SUBSCRIPTION_CHANNELS)
                    .map(|i| crate::SubscriptionChannel::parse(&format!("c{i}")).expect("name"))
                    .collect();
                for channels in [too_many, vec![jobs.clone(), jobs.clone()]] {
                    assert_eq!(
                        session
                            .subscribe(&channels)
                            .await
                            .expect_err("refused")
                            .code,
                        PluginErrorCode::InvalidParams
                    );
                }

                let notice = |statements: Vec<u32>| crate::db_notify::DbCommitNotice {
                    channel: jobs.clone(),
                    statements,
                };
                let reply = session
                    .execute_on_handle(
                        "h",
                        adapter_streamed_request("noticed")
                            .with_commit_notices(vec![notice(vec![0])]),
                    )
                    .await
                    .expect("notices cross");
                assert_eq!(reply.operation_id, "noticed bookclerk_jobs[0]");
                for statements in [vec![3], vec![0, 0, 0]] {
                    let err = session
                        .execute_on_handle(
                            "h",
                            adapter_streamed_request("bad")
                                .with_commit_notices(vec![notice(statements)]),
                        )
                        .await
                        .expect_err("bad notice");
                    assert!(err.message.contains("commit notice"), "{err}");
                }

                let defaults = open_adapter_session(Arc::new(InlineOnlyAdapterPlugin)).await;
                assert_eq!(
                    defaults
                        .subscribe(std::slice::from_ref(&jobs))
                        .await
                        .expect_err("default")
                        .code,
                    PluginErrorCode::Unsupported
                );
                assert_eq!(
                    defaults
                        .await_notifications(&id, 5)
                        .await
                        .expect_err("default")
                        .code,
                    PluginErrorCode::Unsupported
                );
                defaults
                    .unsubscribe(&id)
                    .await
                    .expect("default unsubscribe");

                let bare = AdapterDatabaseSessionClient {
                    client: capnp_rpc::new_client(BareAdapterSession),
                };
                for err in [
                    bare.subscribe(std::slice::from_ref(&jobs))
                        .await
                        .expect_err("unimplemented"),
                    bare.await_notifications(&id, 5)
                        .await
                        .expect_err("unimplemented"),
                    bare.unsubscribe(&id).await.expect_err("unimplemented"),
                ] {
                    assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
                }
            })
            .await;
    }

    /// Every unit-handle method crosses the vat with its arguments and its
    /// reply or error; an adapter that keeps the defaults answers
    /// `unsupported` (and `closeHandle` succeeds); an adapter built before
    /// the methods existed answers `unsupported` naming the method.
    #[tokio::test(flavor = "current_thread")]
    async fn unit_handle_methods_round_trip_over_the_vat() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let session = open_adapter_session(Arc::new(HandleAdapterPlugin)).await;
                let view = session.open_read_view().await.expect("read view");
                assert_eq!((view.id.as_str(), view.replaces_in_place), ("h", false));
                let staged = session.open_staged_unit().await.expect("staged unit");
                assert!(staged.replaces_in_place);
                let reply = session
                    .execute_on_handle("h", adapter_streamed_request("on-handle"))
                    .await
                    .expect("execute on handle");
                assert_eq!(reply.operation_id, "on-handle");
                let rows = session.export_handle_identity("h").await.expect("identity");
                assert_eq!(rows.len(), 1);
                session
                    .import_handle_identity("h", &rows)
                    .await
                    .expect("identity import");
                let err = session
                    .assert_handle_constraints("h")
                    .await
                    .expect_err("violated constraint");
                assert_eq!(err.code, PluginErrorCode::Conflict);
                let commit = session.commit_staged_unit("h").await.expect("commit");
                assert_eq!(commit.unit_ref, "unit-2");
                session.close_handle("h").await.expect("close");
                for err in [
                    session.close_handle("x").await.expect_err("unknown"),
                    session
                        .export_handle_identity("x")
                        .await
                        .expect_err("unknown"),
                    session.commit_staged_unit("x").await.expect_err("unknown"),
                ] {
                    assert_eq!(err.code, PluginErrorCode::NotFound);
                }

                let defaults = open_adapter_session(Arc::new(InlineOnlyAdapterPlugin)).await;
                assert_eq!(
                    defaults.open_read_view().await.expect_err("default").code,
                    PluginErrorCode::Unsupported
                );
                assert_eq!(
                    defaults.open_staged_unit().await.expect_err("default").code,
                    PluginErrorCode::Unsupported
                );
                assert_eq!(
                    defaults
                        .execute_on_handle("h", adapter_streamed_request("x"))
                        .await
                        .expect_err("default")
                        .code,
                    PluginErrorCode::Unsupported
                );
                assert_eq!(
                    defaults
                        .export_handle_identity("h")
                        .await
                        .expect_err("default")
                        .code,
                    PluginErrorCode::Unsupported
                );
                assert_eq!(
                    defaults
                        .import_handle_identity("h", &[])
                        .await
                        .expect_err("default")
                        .code,
                    PluginErrorCode::Unsupported
                );
                assert_eq!(
                    defaults
                        .assert_handle_constraints("h")
                        .await
                        .expect_err("default")
                        .code,
                    PluginErrorCode::Unsupported
                );
                assert_eq!(
                    defaults
                        .commit_staged_unit("h")
                        .await
                        .expect_err("default")
                        .code,
                    PluginErrorCode::Unsupported
                );
                defaults.close_handle("h").await.expect("default close");

                let bare = AdapterDatabaseSessionClient {
                    client: capnp_rpc::new_client(BareAdapterSession),
                };
                let err = bare.open_read_view().await.expect_err("unimplemented");
                assert_eq!(err.code, PluginErrorCode::Unsupported);
                assert!(err.message.contains("openReadView"), "{err}");
                for err in [
                    bare.open_staged_unit().await.expect_err("unimplemented"),
                    bare.execute_on_handle("h", adapter_streamed_request("x"))
                        .await
                        .expect_err("unimplemented"),
                    bare.export_handle_identity("h")
                        .await
                        .expect_err("unimplemented"),
                    bare.import_handle_identity("h", &[])
                        .await
                        .expect_err("unimplemented"),
                    bare.assert_handle_constraints("h")
                        .await
                        .expect_err("unimplemented"),
                    bare.commit_staged_unit("h")
                        .await
                        .expect_err("unimplemented"),
                    bare.close_handle("h").await.expect_err("unimplemented"),
                ] {
                    assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
                }
            })
            .await;
    }

    /// Opens `plugin` over an in-memory vat and returns its adapter session.
    /// The transaction and snapshot handle methods cross the vat with
    /// their options and their typed answers (`transaction_aborted`,
    /// `outcome_unknown`); an adapter that keeps the defaults answers
    /// `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn transaction_handle_methods_round_trip_over_the_vat() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let session = open_adapter_session(Arc::new(HandleAdapterPlugin)).await;
                let snapshot = session
                    .open_snapshot(crate::SnapshotOptions { lifetime_ms: 0 })
                    .await
                    .expect("snapshot");
                assert_eq!(snapshot.id, "h");
                let refused = session
                    .open_snapshot(crate::SnapshotOptions {
                        lifetime_ms: crate::HOST_MAX_SNAPSHOT_MILLIS + 1,
                    })
                    .await
                    .expect_err("too long");
                assert_eq!(refused.code, PluginErrorCode::InvalidParams);
                let txn = session
                    .begin_transaction(crate::TransactionOptions {
                        lifetime_ms: 10,
                        label: "store:test".into(),
                    })
                    .await
                    .expect("begin");
                assert_eq!(txn.id, "h1", "the lifetime crossed the vat");
                let busy = session
                    .begin_transaction(crate::TransactionOptions {
                        lifetime_ms: 0,
                        label: "busy".into(),
                    })
                    .await
                    .expect_err("busy");
                assert_eq!(busy.code, PluginErrorCode::TransactionAborted);
                session.commit_transaction("h").await.expect("commit");
                session.rollback_transaction("h").await.expect("rollback");
                for (handle, code) in [
                    ("lost", PluginErrorCode::OutcomeUnknown),
                    ("skew", PluginErrorCode::TransactionAborted),
                    ("nocode", PluginErrorCode::OutcomeUnknown),
                    ("x", PluginErrorCode::NotFound),
                ] {
                    let err = session
                        .commit_transaction(handle)
                        .await
                        .expect_err("refused commit");
                    assert_eq!(err.code, code, "{handle}");
                }
                session
                    .rollback_transaction("x")
                    .await
                    .expect("rolling back an unknown transaction succeeds");

                let defaults = open_adapter_session(Arc::new(InlineOnlyAdapterPlugin)).await;
                for err in [
                    defaults
                        .open_snapshot(crate::SnapshotOptions::default())
                        .await
                        .expect_err("default"),
                    defaults
                        .begin_transaction(crate::TransactionOptions::default())
                        .await
                        .expect_err("default"),
                    defaults.commit_transaction("h").await.expect_err("default"),
                    defaults
                        .rollback_transaction("h")
                        .await
                        .expect_err("default"),
                ] {
                    assert_eq!(err.code, PluginErrorCode::Unsupported);
                }
            })
            .await;
    }

    async fn open_adapter_session(
        plugin: Arc<dyn PluginWorker>,
    ) -> Box<dyn crate::AdapterDatabaseSession> {
        let (client_end, server_end) = duplex(64 * 1024);
        let (server_r, server_w) = tokio::io::split(server_end);
        let (client_r, client_w) = tokio::io::split(client_end);
        tokio::task::spawn_local(async move {
            let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
        });
        let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
        tokio::task::spawn_local(rpc);
        let adapter = open_default(&client)
            .await
            .database_adapter
            .expect("databaseAdapter exported");
        adapter.open_session().await.expect("open_session")
    }

    /// An adapter session built before `executeStreamed` existed: every
    /// method keeps the generated default, which answers `unimplemented`.
    struct BareAdapterSession;

    impl adapter_database_session_capnp::Server for BareAdapterSession {}

    /// An adapter session whose `executeStreamed` fails in transport.
    struct FailingAdapterSession;

    impl adapter_database_session_capnp::Server for FailingAdapterSession {
        async fn execute_streamed(
            self: Rc<Self>,
            _params: adapter_database_session_capnp::ExecuteStreamedParams,
            _results: adapter_database_session_capnp::ExecuteStreamedResults,
        ) -> capnp::Result<()> {
            Err(capnp::Error::failed("adapter exploded".into()))
        }
    }

    /// A host database built before `executeStreamed` existed.
    struct BareGuestDatabase;

    impl guest_database_capnp::Server for BareGuestDatabase {}

    /// A host database whose `executeStreamed` fails in transport.
    struct FailingGuestDatabase;

    impl guest_database_capnp::Server for FailingGuestDatabase {
        async fn execute_streamed(
            self: Rc<Self>,
            _params: guest_database_capnp::ExecuteStreamedParams,
            _results: guest_database_capnp::ExecuteStreamedResults,
        ) -> capnp::Result<()> {
            Err(capnp::Error::failed("host exploded".into()))
        }
    }

    /// Answers from the product id, or asks the caller to slow down.
    struct PricingStore {
        /// Fail every batch with a rate limit instead of answering.
        limited: bool,
    }

    #[async_trait::async_trait(?Send)]
    impl ContentSource for PricingStore {
        async fn purchase_hint(&self, params: PurchaseHintParams) -> Result<Option<PurchaseHint>> {
            if self.limited {
                return Err(PluginError::rate_limited(
                    "slow down",
                    Some(std::time::Duration::from_secs(9)),
                ));
            }
            Ok(params.product_id.map(|product_id| PurchaseHint {
                product_id,
                ..PurchaseHint::default()
            }))
        }
    }

    /// A batch crosses the wire in order, `None` stays `None`, and a rate
    /// limit keeps its code.
    #[tokio::test(flavor = "current_thread")]
    async fn purchase_hints_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let queries = vec![
                    PurchaseHintParams {
                        product_id: Some("a".into()),
                        ..PurchaseHintParams::default()
                    },
                    PurchaseHintParams::default(),
                    PurchaseHintParams {
                        product_id: Some("c".into()),
                        ..PurchaseHintParams::default()
                    },
                ];
                let answers = client
                    .purchase_hints_results(PurchaseHintsParams { queries })
                    .await
                    .expect("a batch");
                let ids: Vec<Option<String>> = answers
                    .into_iter()
                    .map(|r| r.found.then_some(r.hint.product_id))
                    .collect();
                assert_eq!(ids, vec![Some("a".into()), None, Some("c".into())]);

                let limited = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: true }),
                    }),
                };
                let err = limited
                    .purchase_hints_results(PurchaseHintsParams {
                        queries: vec![PurchaseHintParams::default()],
                    })
                    .await
                    .expect_err("a rate limit");
                assert_eq!(err.code, PluginErrorCode::RateLimited, "{err}");
            })
            .await;
    }

    /// Echoes a sign-in request back as the page body, or refuses one for
    /// an unknown session.
    struct SignInStore;

    #[async_trait::async_trait(?Send)]
    impl ContentSource for SignInStore {
        async fn login_request(&self, params: SignInRequest) -> Result<SignInResponse> {
            if params.session_id != "s1" {
                return Err(PluginError::not_found("unknown sign-in session"));
            }
            Ok(SignInResponse {
                status: 302,
                headers: vec![crate::OriginHeader {
                    name: "location".into(),
                    value: format!("{}/next", params.target),
                }],
                body: [params.method.as_bytes(), b" ", params.body.as_slice()].concat(),
                finished: params.method == "POST",
                form: vec![crate::SignInForm {
                    action: params.target,
                    error: Some("Wrong password".into()),
                    fields: vec![crate::SignInField {
                        name: "store".into(),
                        label: "Store".into(),
                        kind: crate::SignInFieldKind::Choice,
                        value: Some("us".into()),
                        options: vec![crate::SignInFieldOption {
                            value: "us".into(),
                            label: "United States".into(),
                        }],
                    }],
                    submit_label: "Sign in".into(),
                    ..crate::SignInForm::default()
                }],
            })
        }
    }

    /// A sign-in request and its answer cross the wire unchanged, a guest
    /// error keeps its code, and a guest without the method answers
    /// `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn login_request_round_trips_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(SignInStore),
                    }),
                };
                let request = SignInRequest {
                    session_id: "s1".into(),
                    method: "POST".into(),
                    target: "/sign-in/abc/ap".into(),
                    headers: vec![crate::OriginHeader {
                        name: "content-type".into(),
                        value: "application/x-www-form-urlencoded".into(),
                    }],
                    body: b"email=a".to_vec(),
                };
                let answer = client.login_request(request.clone()).await.expect("answer");
                assert_eq!(answer.status, 302);
                assert_eq!(answer.headers[0].value, "/sign-in/abc/ap/next");
                assert_eq!(answer.body, b"POST email=a");
                assert!(answer.finished, "the sign-in is over");
                let form = &answer.form[0];
                assert_eq!(form.error.as_deref(), Some("Wrong password"));
                assert_eq!(form.note, None);
                assert_eq!(form.fields[0].kind, crate::SignInFieldKind::Choice);
                assert_eq!(form.fields[0].options[0].label, "United States");

                let err = client
                    .login_request(SignInRequest {
                        session_id: "other".into(),
                        ..request.clone()
                    })
                    .await
                    .expect_err("unknown session");
                assert_eq!(err.code, PluginErrorCode::NotFound, "{err}");

                let old_guest = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let err = old_guest
                    .login_request(request)
                    .await
                    .expect_err("no sign-in pages");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
            })
            .await;
    }

    /// Answers a quality offer for title `hi`, nothing for the others, and
    /// hands back refreshed credentials.
    struct OfferStore;

    #[async_trait::async_trait(?Send)]
    impl ContentSource for OfferStore {
        async fn list_series(
            &self,
            params: crate::ListSeriesParams,
        ) -> Result<crate::EntityListing> {
            if params.store_series_id != "S1" {
                return Ok(crate::EntityListing::default());
            }
            Ok(crate::EntityListing {
                found: true,
                profile: crate::EntityProfile {
                    name: params.name,
                    description: Some("A long saga.".into()),
                    image_url: Some("https://img.example/s1.jpg".into()),
                    url: None,
                },
                hits: vec![crate::CatalogHit {
                    product_id: "B1".into(),
                    title: "Book One".into(),
                    credits: vec![crate::Credit {
                        name: "Ann Author".into(),
                        role: crate::CreditRole::Author,
                        level: crate::CreditLevel::RoleDefault,
                        store_contributor_id: Some("A1".into()),
                    }],
                    series_entries: vec![crate::SeriesEntry {
                        name: "Saga".into(),
                        position: Some("1".into()),
                        store_series_id: Some("S1".into()),
                    }],
                    ..crate::CatalogHit::default()
                }],
                next_page: Some(params.page.max(1) + 1),
                total: Some(9),
            })
        }

        async fn list_contributor(
            &self,
            _params: crate::ListContributorParams,
        ) -> Result<crate::EntityListing> {
            Err(PluginError::rate_limited("slow down", None))
        }

        async fn list_feeds(&self) -> Result<crate::FeedList> {
            Ok(crate::FeedList {
                feeds: vec![crate::FeedDescriptor {
                    feed_id: "fiction".into(),
                    title: "Fiction bestsellers".into(),
                    subtitle: Some("This week".into()),
                    kind: crate::FeedKind::Bestseller,
                    regions: vec!["us".into()],
                    languages: vec!["en".into()],
                    refresh_every_hours: Some(168),
                    attribution: crate::FeedAttribution {
                        label: "Data from Example Lists".into(),
                        url: Some("https://lists.example/fiction".into()),
                    },
                    media_kinds: vec![crate::MediaKind::Print, crate::MediaKind::Ebook],
                }],
            })
        }

        async fn read_feed(&self, params: crate::ReadFeedParams) -> Result<crate::FeedPage> {
            if params.feed_id != "fiction" {
                return Err(PluginError::not_found("no such feed"));
            }
            Ok(crate::FeedPage {
                list_date: Some("2026-12-06".into()),
                entries: vec![crate::FeedEntry {
                    rank: 1,
                    previous_rank: Some(3),
                    weeks_on_list: Some(12),
                    hit: crate::CatalogHit {
                        product_id: "9780000000001".into(),
                        title: "Book One".into(),
                        media_kind: crate::MediaKind::Print,
                        identifiers: vec![crate::Identifier {
                            scheme: crate::IdentifierScheme::Isbn,
                            value: "9780000000001".into(),
                            marketplace: None,
                        }],
                        ..crate::CatalogHit::default()
                    },
                }],
                next_cursor: params.cursor.is_empty().then(|| String::from("p2")),
            })
        }

        async fn list_episodes(
            &self,
            params: crate::ListEpisodesParams,
        ) -> Result<crate::EpisodePage> {
            if params.address.is_none() {
                return Err(PluginError::not_found("no such show"));
            }
            Ok(crate::EpisodePage {
                show: crate::ScanBook {
                    product_id: "show".into(),
                    title: "The Example Hour".into(),
                    ..crate::ScanBook::default()
                },
                episodes: vec![crate::Episode {
                    record: crate::ScanBook {
                        product_id: format!("{}:{}", params.show_id, params.limit),
                        parent_product_id: Some("show".into()),
                        ..crate::ScanBook::default()
                    },
                    kind: crate::EpisodeKind::Bonus,
                    season: 2,
                    number: 7,
                    duration_ms: 61_000,
                    url: Some("https://example.org/7".into()),
                }],
                next_cursor: "p2".into(),
                token: params.token,
                next_check_ms: 3_600_000,
                ended: true,
                moved_to: Some("https://example.org/new".into()),
                website: Some("https://example.org/".into()),
                personal: true,
                unchanged: false,
            })
        }

        async fn list_wanted_titles(
            &self,
            params: crate::ListWantedTitlesParams,
        ) -> Result<crate::WantedTitles> {
            if params.account_id.is_empty() {
                return Err(PluginError::rate_limited("slow down", None));
            }
            Ok(crate::WantedTitles {
                titles: vec![crate::WantedTitle {
                    store_ref: format!("{}:{}", params.account_id, params.cursor),
                    title: "Book One".into(),
                    authors: vec!["Ann Author".into()],
                    identifiers: vec![crate::Identifier {
                        scheme: crate::IdentifierScheme::Isbn,
                        value: "9780000000001".into(),
                        marketplace: None,
                    }],
                    cover_url: Some("https://img.example/1.jpg".into()),
                    ..crate::WantedTitle::default()
                }],
                next_cursor: if params.cursor.is_empty() {
                    "p2".into()
                } else {
                    String::new()
                },
                refreshed_credentials: Some(params.credential.credentials),
            })
        }

        async fn quality_offers(
            &self,
            params: crate::QualityOffersParams,
        ) -> Result<crate::QualityOffersResult> {
            if params.account_id.is_empty() {
                return Err(PluginError::rate_limited("slow down", None));
            }
            Ok(crate::QualityOffersResult {
                offers: params
                    .title_ids
                    .iter()
                    .map(|id| crate::TitleQualityOffer {
                        found: id == "hi",
                        offer: if id == "hi" {
                            crate::QualityOffer {
                                codec: crate::OfferedCodec::Aac,
                                aac_profile: crate::OfferedAacProfile::Xhe,
                                bitrate_kbps: Some(137),
                                sample_rate_hz: Some(44_100),
                                channels: Some(2),
                            }
                        } else {
                            crate::QualityOffer::default()
                        },
                    })
                    .collect(),
                refreshed_credentials: Some(br#"{"t":1}"#.to_vec()),
            })
        }

        async fn refresh_credentials(
            &self,
            params: crate::RefreshCredentialsParams,
        ) -> Result<crate::RefreshCredentialsResult> {
            Ok(crate::RefreshCredentialsResult {
                refreshed_credentials: (params.refresh_within_ms > 0)
                    .then(|| br#"{"t":2}"#.to_vec()),
                valid_until_unix_ms: Some(1_700_000_000_000),
            })
        }
    }

    /// A refresh crosses the wire with its window, its new sign-in and its
    /// expiry; a store without the method answers `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn refresh_credentials_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(OfferStore),
                    }),
                };
                let params = crate::RefreshCredentialsParams {
                    account_id: "a".into(),
                    credentials: b"{}".to_vec(),
                    refresh_within_ms: 60_000,
                    ..crate::RefreshCredentialsParams::default()
                };
                let result = client
                    .refresh_credentials(params.clone())
                    .await
                    .expect("refreshed");
                assert_eq!(
                    result.refreshed_credentials.as_deref(),
                    Some(&br#"{"t":2}"#[..])
                );
                assert_eq!(result.valid_until_unix_ms, Some(1_700_000_000_000));
                let still = client
                    .refresh_credentials(crate::RefreshCredentialsParams::default())
                    .await
                    .expect("nothing to refresh");
                assert!(still.refreshed_credentials.is_none());

                let plain = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let err = plain
                    .refresh_credentials(params)
                    .await
                    .expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
            })
            .await;
    }

    /// A series page crosses the wire with its profile, hits, store ids and
    /// paging; an unknown id is not found; a rate limit keeps its code; and a
    /// store without the methods answers `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn entity_listings_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(OfferStore),
                    }),
                };
                let params = crate::ListSeriesParams {
                    store_series_id: "S1".into(),
                    name: Some("Saga".into()),
                    region: "us".into(),
                    page: 1,
                    limit: 20,
                };
                let page = client.list_series(params.clone()).await.expect("series");
                assert!(page.found);
                assert_eq!(page.profile.name.as_deref(), Some("Saga"));
                assert_eq!(page.next_page, Some(2));
                assert_eq!(page.total, Some(9));
                assert_eq!(
                    page.hits[0].credits[0].store_contributor_id.as_deref(),
                    Some("A1")
                );
                assert_eq!(
                    page.hits[0].series_entries[0].store_series_id.as_deref(),
                    Some("S1")
                );
                let missing = client
                    .list_series(crate::ListSeriesParams {
                        store_series_id: "nope".into(),
                        ..params.clone()
                    })
                    .await
                    .expect("not found");
                assert!(!missing.found && missing.hits.is_empty());
                let err = client
                    .list_contributor(crate::ListContributorParams::default())
                    .await
                    .expect_err("limited");
                assert_eq!(err.code, PluginErrorCode::RateLimited, "{err}");

                let plain = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let err = plain.list_series(params).await.expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
                let err = plain
                    .list_contributor(crate::ListContributorParams::default())
                    .await
                    .expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
            })
            .await;
    }

    /// Feeds cross the wire with every descriptor and entry field, an
    /// unknown feed keeps its `not_found` code, and a store without the
    /// methods answers `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn feeds_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(OfferStore),
                    }),
                };
                let list = client.list_feeds().await.expect("feeds");
                let feed = &list.feeds[0];
                assert_eq!(feed.feed_id, "fiction");
                assert_eq!(feed.kind, crate::FeedKind::Bestseller);
                assert_eq!(feed.refresh_every_hours, Some(168));
                assert_eq!(
                    feed.attribution.url.as_deref(),
                    Some("https://lists.example/fiction")
                );
                assert_eq!(
                    feed.media_kinds,
                    vec![crate::MediaKind::Print, crate::MediaKind::Ebook]
                );
                let params = crate::ReadFeedParams {
                    feed_id: "fiction".into(),
                    region: "us".into(),
                    cursor: String::new(),
                    limit: 15,
                };
                let page = client.read_feed(params.clone()).await.expect("page");
                assert_eq!(page.list_date.as_deref(), Some("2026-12-06"));
                assert_eq!(page.next_cursor.as_deref(), Some("p2"));
                let entry = &page.entries[0];
                assert_eq!(
                    (entry.rank, entry.previous_rank, entry.weeks_on_list),
                    (1, Some(3), Some(12))
                );
                assert_eq!(entry.hit.media_kind, crate::MediaKind::Print);
                assert_eq!(entry.hit.identifiers[0].value, "9780000000001");
                let err = client
                    .read_feed(crate::ReadFeedParams {
                        feed_id: "nope".into(),
                        ..params.clone()
                    })
                    .await
                    .expect_err("unknown feed");
                assert_eq!(err.code, PluginErrorCode::NotFound, "{err}");

                let plain = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let err = plain.list_feeds().await.expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
                let err = plain.read_feed(params).await.expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
            })
            .await;
    }

    /// A storefront that answers more feeds or entries than the bounds.
    struct FloodStore;

    #[async_trait::async_trait(?Send)]
    impl ContentSource for FloodStore {
        async fn list_feeds(&self) -> Result<crate::FeedList> {
            Ok(crate::FeedList {
                feeds: vec![crate::FeedDescriptor::default(); crate::MAX_FEEDS + 1],
            })
        }

        async fn read_feed(&self, _params: crate::ReadFeedParams) -> Result<crate::FeedPage> {
            Ok(crate::FeedPage {
                entries: vec![crate::FeedEntry::default(); crate::MAX_FEED_PAGE + 1],
                ..crate::FeedPage::default()
            })
        }
    }

    /// A feed reply decodes under a traversal budget the size of its own
    /// message, the budget the workerd bridge reads replies with: no
    /// pointer is followed twice.
    #[test]
    fn feed_replies_decode_within_a_message_sized_traversal_budget() {
        fn tight(bytes: &[u8]) -> capnp::message::Reader<capnp::serialize::OwnedSegments> {
            let mut opts = capnp::message::ReaderOptions::new();
            opts.traversal_limit_in_words(Some(bytes.len() / 8 + 16));
            capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts).unwrap()
        }
        let feed = |id: &str| crate::FeedDescriptor {
            feed_id: id.into(),
            title: format!("List {id}"),
            kind: crate::FeedKind::Bestseller,
            attribution: crate::FeedAttribution {
                label: "Lists".into(),
                url: Some("https://lists.example".into()),
            },
            ..crate::FeedDescriptor::default()
        };
        let list = crate::FeedList {
            feeds: vec![feed("a"), feed("b"), feed("c")],
        };
        let mut message = capnp::message::Builder::new_default();
        crate::write_feed_list_reply(
            message.init_root::<crate::plugin_capnp::feed_list_reply::Builder<'_>>(),
            &Ok(list.clone()),
        )
        .unwrap();
        let bytes = capnp::serialize::write_message_to_words(&message);
        let reader = tight(&bytes);
        let decoded = decode_feed_list_reply(reader.get_root().unwrap()).unwrap();
        assert_eq!(decoded, list);

        let page = crate::FeedPage {
            list_date: Some("2026-12-06".into()),
            entries: (1..=20)
                .map(|rank| crate::FeedEntry {
                    rank,
                    hit: crate::CatalogHit {
                        product_id: format!("p{rank}"),
                        title: format!("Book {rank}"),
                        ..crate::CatalogHit::default()
                    },
                    ..crate::FeedEntry::default()
                })
                .collect(),
            next_cursor: Some("p2".into()),
        };
        let mut message = capnp::message::Builder::new_default();
        crate::write_feed_page_reply(
            message.init_root::<crate::plugin_capnp::feed_page_reply::Builder<'_>>(),
            &Ok(page.clone()),
        )
        .unwrap();
        let bytes = capnp::serialize::write_message_to_words(&message);
        let reader = tight(&bytes);
        let decoded = decode_feed_page_reply(reader.get_root().unwrap()).unwrap();
        assert_eq!(decoded, page);
    }

    /// Full personal-state read and write replies decode under a traversal
    /// budget the size of their own message, the budget the workerd bridge
    /// reads replies with: the counted list is not read twice.
    #[test]
    fn personal_state_replies_decode_within_a_message_sized_traversal_budget() {
        fn tight(bytes: &[u8]) -> capnp::message::Reader<capnp::serialize::OwnedSegments> {
            let mut opts = capnp::message::ReaderOptions::new();
            opts.traversal_limit_in_words(Some(bytes.len() / 8 + 16));
            capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts).unwrap()
        }
        let read = ReadPersonalStateResult {
            entries: (0..crate::MAX_PERSONAL_STATE_BATCH)
                .map(|n| crate::PersonalStateEntry {
                    product_id: format!("p{n}"),
                    ..crate::PersonalStateEntry::default()
                })
                .collect(),
            next_cursor: "next".into(),
            sync_token: String::new(),
            refreshed_credentials: Some(vec![1, 2, 3]),
        };
        let mut message = capnp::message::Builder::new_default();
        crate::write_read_personal_state_reply(
            message.init_root::<crate::plugin_capnp::read_personal_state_reply::Builder<'_>>(),
            &Ok(read.clone()),
        )
        .unwrap();
        let bytes = capnp::serialize::write_message_to_words(&message);
        let reader = tight(&bytes);
        assert_eq!(
            decode_read_personal_state_reply(reader.get_root().unwrap()).unwrap(),
            read
        );

        let write = WritePersonalStateResult {
            outcomes: (0..crate::MAX_PERSONAL_STATE_BATCH)
                .map(|n| crate::PersonalWriteOutcome {
                    product_id: format!("p{n}"),
                    status: crate::PersonalWriteStatus::Applied,
                    code: None,
                    message: None,
                })
                .collect(),
            refreshed_credentials: None,
            stop_code: Some("rate_limited".into()),
            stop_message: Some("slow down".into()),
            stop_retry_after_ms: Some(5_000),
        };
        let mut message = capnp::message::Builder::new_default();
        crate::write_write_personal_state_reply(
            message.init_root::<crate::plugin_capnp::write_personal_state_reply::Builder<'_>>(),
            &Ok(write.clone()),
        )
        .unwrap();
        let bytes = capnp::serialize::write_message_to_words(&message);
        let reader = tight(&bytes);
        assert_eq!(
            decode_write_personal_state_reply(reader.get_root().unwrap()).unwrap(),
            write
        );
    }

    /// A feed list or page over its bound is refused from its length,
    /// before its items are decoded.
    #[tokio::test(flavor = "current_thread")]
    async fn feed_replies_over_their_bounds_are_refused_before_decoding() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(FloodStore),
                    }),
                };
                let err = client.list_feeds().await.expect_err("too many feeds");
                assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
                let err = client
                    .read_feed(crate::ReadFeedParams::default())
                    .await
                    .expect_err("too many entries");
                assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
            })
            .await;
    }

    /// A page of wanted titles crosses the wire with its account, cursor and
    /// refreshed sign-in, a rate limit keeps its code, and a store without
    /// the method answers `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn wanted_titles_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(OfferStore),
                    }),
                };
                let params = crate::ListWantedTitlesParams {
                    account_id: "a".into(),
                    credential: crate::AccountCredential {
                        account_id: "a".into(),
                        credentials: b"{}".to_vec(),
                        ..crate::AccountCredential::default()
                    },
                    cursor: String::new(),
                };
                let first = client
                    .list_wanted_titles(params.clone())
                    .await
                    .expect("first page");
                assert_eq!(first.next_cursor, "p2");
                assert_eq!(first.refreshed_credentials.as_deref(), Some(&b"{}"[..]));
                let title = &first.titles[0];
                assert_eq!(title.store_ref, "a:");
                assert_eq!(title.title, "Book One");
                assert_eq!(title.authors, ["Ann Author"]);
                assert_eq!(title.identifiers[0].value, "9780000000001");
                assert_eq!(
                    title.cover_url.as_deref(),
                    Some("https://img.example/1.jpg")
                );
                let last = client
                    .list_wanted_titles(crate::ListWantedTitlesParams {
                        cursor: "p2".into(),
                        ..params.clone()
                    })
                    .await
                    .expect("last page");
                assert_eq!(last.titles[0].store_ref, "a:p2");
                assert!(last.next_cursor.is_empty());

                let err = client
                    .list_wanted_titles(crate::ListWantedTitlesParams::default())
                    .await
                    .expect_err("a rate limit");
                assert_eq!(err.code, PluginErrorCode::RateLimited, "{err}");

                let plain = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let err = plain
                    .list_wanted_titles(params)
                    .await
                    .expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
            })
            .await;
    }

    /// A page of episodes crosses the wire whole, a missing show keeps its
    /// code, and a store without the method answers `unsupported`.
    #[tokio::test(flavor = "current_thread")]
    async fn episodes_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(OfferStore),
                    }),
                };
                let params = crate::ListEpisodesParams {
                    show_id: "show".into(),
                    address: Some("https://example.org/feed".into()),
                    token: "t1".into(),
                    limit: 200,
                    ..crate::ListEpisodesParams::default()
                };
                let page = client.list_episodes(params.clone()).await.expect("page");
                assert_eq!(
                    page,
                    ContentSource::list_episodes(&OfferStore, params.clone())
                        .await
                        .expect("direct")
                );
                let err = client
                    .list_episodes(crate::ListEpisodesParams::default())
                    .await
                    .expect_err("no address");
                assert_eq!(err.code, PluginErrorCode::NotFound, "{err}");

                let plain = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let err = plain.list_episodes(params).await.expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
            })
            .await;
    }

    /// Offers cross the wire in order with every stream field, a store
    /// without the method answers `unsupported`, and a rate limit keeps
    /// its code.
    #[tokio::test(flavor = "current_thread")]
    async fn quality_offers_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(OfferStore),
                    }),
                };
                let params = crate::QualityOffersParams {
                    account_id: "a".into(),
                    credentials: Some(b"{}".to_vec()),
                    title_ids: vec!["lo".into(), "hi".into()],
                    ..crate::QualityOffersParams::default()
                };
                let result = client.quality_offers(params.clone()).await.expect("offers");
                assert_eq!(result.offers.len(), 2);
                assert!(!result.offers[0].found);
                assert!(result.offers[1].found);
                assert_eq!(result.offers[1].offer.codec, crate::OfferedCodec::Aac);
                assert_eq!(
                    result.offers[1].offer.aac_profile,
                    crate::OfferedAacProfile::Xhe
                );
                assert_eq!(result.offers[1].offer.bitrate_kbps, Some(137));
                assert_eq!(result.offers[1].offer.sample_rate_hz, Some(44_100));
                assert_eq!(result.offers[1].offer.channels, Some(2));
                assert_eq!(
                    result.refreshed_credentials.as_deref(),
                    Some(&br#"{"t":1}"#[..])
                );

                let err = client
                    .quality_offers(crate::QualityOffersParams::default())
                    .await
                    .expect_err("a rate limit");
                assert_eq!(err.code, PluginErrorCode::RateLimited, "{err}");

                let plain = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(PricingStore { limited: false }),
                    }),
                };
                let err = plain.quality_offers(params).await.expect_err("unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
            })
            .await;
    }

    /// Answers a title lookup with two priced records, a query naming nothing
    /// as not finished, and anything else with a bare hint.
    struct TitleStore;

    #[async_trait::async_trait(?Send)]
    impl ContentSource for TitleStore {
        async fn purchase_hint_result(
            &self,
            params: PurchaseHintParams,
        ) -> Result<PurchaseHintResult> {
            if params == PurchaseHintParams::default() {
                return Ok(crate::untried_result());
            }
            let priced = |id: &str| crate::PricedRecord {
                record: CatalogHit {
                    product_id: id.into(),
                    ..CatalogHit::default()
                },
                hint: PurchaseHint {
                    product_id: id.into(),
                    ..PurchaseHint::default()
                },
            };
            let hint = PurchaseHint {
                product_id: "pick".into(),
                ..PurchaseHint::default()
            };
            Ok(PurchaseHintResult {
                found: true,
                hint,
                records: if params.lookup == crate::PriceLookup::Title {
                    vec![priced("narrated"), priced("cast")]
                } else {
                    Vec::new()
                },
                incomplete: false,
            })
        }
    }

    /// Title-search records and the mark of an unfinished lookup cross the
    /// wire for one query and for a batch, and the bare-hint method still
    /// answers with the store's pick.
    #[tokio::test(flavor = "current_thread")]
    async fn purchase_hint_records_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = ContentSourceClient {
                    client: capnp_rpc::new_client(ContentSourceServer {
                        inner: Arc::new(TitleStore),
                    }),
                };
                let by_title = PurchaseHintParams {
                    title: Some("Known".into()),
                    lookup: crate::PriceLookup::Title,
                    ..PurchaseHintParams::default()
                };
                let one = client
                    .purchase_hint_result(by_title.clone())
                    .await
                    .expect("one");
                let ids: Vec<String> = one
                    .records
                    .iter()
                    .map(|priced| priced.record.product_id.clone())
                    .collect();
                assert_eq!(ids, vec!["narrated".to_string(), "cast".to_string()]);
                assert_eq!(one.hint.product_id, "pick");

                let batch = client
                    .purchase_hints_results(PurchaseHintsParams {
                        queries: vec![PurchaseHintParams::default(), by_title.clone()],
                    })
                    .await
                    .expect("batch");
                let counts: Vec<usize> = batch.iter().map(|r| r.records.len()).collect();
                assert_eq!(counts, vec![0, 2]);
                let unfinished: Vec<bool> = batch.iter().map(|r| r.incomplete).collect();
                assert_eq!(unfinished, vec![true, false]);
                assert!(!batch[0].found);

                let bare = client.purchase_hint(by_title).await.expect("bare");
                assert_eq!(bare.map(|h| h.product_id).as_deref(), Some("pick"));
            })
            .await;
    }

    /// Answers after a short wait, counting how many lookups run at once.
    struct SlowStore {
        /// Lookups running right now.
        running: std::cell::Cell<usize>,
        /// Most lookups seen running at once.
        peak: std::cell::Cell<usize>,
    }

    #[async_trait::async_trait(?Send)]
    impl ContentSource for SlowStore {
        async fn purchase_hint(&self, params: PurchaseHintParams) -> Result<Option<PurchaseHint>> {
            self.running.set(self.running.get() + 1);
            self.peak.set(self.peak.get().max(self.running.get()));
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            self.running.set(self.running.get() - 1);
            Ok(params.product_id.map(|product_id| PurchaseHint {
                product_id,
                ..PurchaseHint::default()
            }))
        }
    }

    /// The default batch runs a handful of one-title lookups at once and
    /// still answers each query in its own place.
    #[tokio::test(flavor = "current_thread")]
    async fn default_purchase_hints_overlaps_lookups_in_order() {
        let store = SlowStore {
            running: std::cell::Cell::new(0),
            peak: std::cell::Cell::new(0),
        };
        let queries: Vec<PurchaseHintParams> = (0..10)
            .map(|n| PurchaseHintParams {
                product_id: (n % 3 != 0).then(|| format!("p{n}")),
                ..PurchaseHintParams::default()
            })
            .collect();
        let answers = store
            .purchase_hints_results(PurchaseHintsParams { queries })
            .await
            .expect("a batch");
        let ids: Vec<Option<String>> = answers
            .into_iter()
            .map(|r| r.found.then_some(r.hint.product_id))
            .collect();
        let want: Vec<Option<String>> = (0..10)
            .map(|n| (n % 3 != 0).then(|| format!("p{n}")))
            .collect();
        assert_eq!(ids, want);
        assert_eq!(store.peak.get(), crate::PURCHASE_HINTS_CONCURRENCY);
    }

    /// Host `EVENTS` binding for the read round trip: records each request
    /// and answers with a fixed page, or `forbidden` for the type `secret`.
    struct PagePublisher {
        /// Requests the server decoded, in order.
        seen: Mutex<Vec<EventReadRequest>>,
    }

    #[async_trait::async_trait(?Send)]
    impl EventPublisher for PagePublisher {
        async fn publish(&self, _event: PluginEvent) -> Result<PublishOk> {
            Ok(PublishOk::default())
        }

        async fn read(&self, request: EventReadRequest) -> Result<EventReadPage> {
            let forbidden = request.types.iter().any(|t| t == "secret");
            self.seen.lock().expect("lock").push(request);
            if forbidden {
                return Err(PluginError::forbidden("not a consented subscription"));
            }
            Ok(EventReadPage {
                events: vec![DomainEvent {
                    event_id: "e1".into(),
                    event_type: "demo.pinged".into(),
                    schema_version: 1,
                    occurred_at_unix_ms: 5_000,
                    account_id: "acct".into(),
                    source: "demo".into(),
                    payload: b"{}".to_vec(),
                    deduplication_key: "e1".into(),
                    ..DomainEvent::default()
                }],
                cursor: "v1.aa.bb".into(),
                more: true,
                expired_event_ids: vec!["e1".into()],
                truncated: true,
            })
        }
    }

    /// Publisher that keeps the trait's default `read`.
    struct PublishOnly;

    #[async_trait::async_trait(?Send)]
    impl EventPublisher for PublishOnly {
        async fn publish(&self, _event: PluginEvent) -> Result<PublishOk> {
            Ok(PublishOk::default())
        }
    }

    /// `EventPublisher.read` carries the request and the page across Cap'n
    /// Proto unchanged, carries a host refusal with its code, and the server
    /// refuses an oversized cursor or type list before the host sees it.
    #[tokio::test(flavor = "current_thread")]
    async fn event_reads_round_trip_over_capnp() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let host = Arc::new(PagePublisher {
                    seen: Mutex::new(Vec::new()),
                });
                let client = EventPublisherClient {
                    client: capnp_rpc::new_client(EventPublisherServer {
                        inner: host.clone(),
                    }),
                };
                let request = EventReadRequest {
                    after: "v1.01.02".into(),
                    since_unix_ms: 7,
                    types: vec!["demo.pinged".into(), "demo.ponged".into()],
                    limit: 3,
                };
                let page = client.read(request.clone()).await.expect("a page");
                assert_eq!(page.cursor, "v1.aa.bb");
                assert!(page.more && page.truncated);
                assert_eq!(page.expired_event_ids, vec!["e1".to_string()]);
                assert_eq!(page.events.len(), 1);
                assert_eq!(page.events[0].event_type, "demo.pinged");
                assert_eq!(page.events[0].payload, b"{}".to_vec());
                assert_eq!(host.seen.lock().expect("lock").as_slice(), &[request]);

                let err = client
                    .read(EventReadRequest {
                        types: vec!["secret".into()],
                        ..EventReadRequest::default()
                    })
                    .await
                    .expect_err("a refusal");
                assert_eq!(err.code, PluginErrorCode::Forbidden, "{err}");

                let long_cursor = client
                    .read(EventReadRequest {
                        after: "x".repeat(MAX_EVENT_CURSOR_BYTES as usize + 1),
                        ..EventReadRequest::default()
                    })
                    .await
                    .expect_err("an oversized cursor");
                assert_eq!(long_cursor.code, PluginErrorCode::InvalidCursor);

                let many_types = client
                    .read(EventReadRequest {
                        types: (0..=MAX_LIST_PAGE).map(|i| format!("t{i}")).collect(),
                        ..EventReadRequest::default()
                    })
                    .await
                    .expect_err("too many types");
                assert_eq!(many_types.code, PluginErrorCode::PayloadTooLarge);
                assert_eq!(host.seen.lock().expect("lock").len(), 2);

                let publish_only = EventPublisherClient {
                    client: capnp_rpc::new_client(EventPublisherServer {
                        inner: Arc::new(PublishOnly),
                    }),
                };
                let unsupported = publish_only
                    .read(EventReadRequest::default())
                    .await
                    .expect_err("the default read");
                assert_eq!(unsupported.code, PluginErrorCode::Unsupported);
            })
            .await;
    }

    /// A page that breaks its bounds is refused when the guest decodes it.
    #[test]
    fn event_read_pages_are_bounded_on_decode() {
        let mut message = capnp::message::Builder::new_default();
        write_event_read_page(
            message.init_root::<event_read_page::Builder<'_>>(),
            &EventReadPage {
                cursor: "x".repeat(MAX_EVENT_CURSOR_BYTES as usize + 1),
                ..EventReadPage::default()
            },
        )
        .expect("encode page");
        let err = read_event_read_page(
            message
                .get_root_as_reader::<event_read_page::Reader<'_>>()
                .expect("page root"),
        )
        .expect_err("an oversized cursor");
        assert_eq!(err.code, PluginErrorCode::InvalidCursor);

        let mut message = capnp::message::Builder::new_default();
        write_event_read_page(
            message.init_root::<event_read_page::Builder<'_>>(),
            &EventReadPage {
                events: vec![DomainEvent::default(); MAX_LIST_PAGE as usize + 1],
                ..EventReadPage::default()
            },
        )
        .expect("encode page");
        let err = read_event_read_page(
            message
                .get_root_as_reader::<event_read_page::Reader<'_>>()
                .expect("page root"),
        )
        .expect_err("too many events");
        assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
    }

    /// A peer that answers `executeStreamed` with `unimplemented` is reported
    /// as `unsupported`, so callers fall back to inline reads; any other
    /// transport failure stays `unavailable`.
    #[tokio::test(flavor = "current_thread")]
    async fn execute_streamed_clients_map_unimplemented_to_unsupported() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let bare = AdapterDatabaseSessionClient {
                    client: capnp_rpc::new_client(BareAdapterSession),
                };
                let err = bare
                    .execute_streamed(adapter_streamed_request("old-adapter"))
                    .await
                    .expect_err("an unimplemented method");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
                assert!(
                    err.message
                        .contains("AdapterDatabaseSession.executeStreamed"),
                    "{err}"
                );
                let failing = AdapterDatabaseSessionClient {
                    client: capnp_rpc::new_client(FailingAdapterSession),
                };
                let err = failing
                    .execute_streamed(adapter_streamed_request("broken-adapter"))
                    .await
                    .expect_err("a failed call");
                assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");
                assert!(err.message.contains("adapter exploded"), "{err}");

                let bare = GuestDatabaseClient {
                    client: capnp_rpc::new_client(BareGuestDatabase),
                };
                let err = bare
                    .execute_streamed(streamed_probe_request("old-host"))
                    .await
                    .expect_err("an unimplemented method");
                assert_eq!(err.code, PluginErrorCode::Unsupported, "{err}");
                assert!(
                    err.message.contains("GuestDatabase.executeStreamed"),
                    "{err}"
                );
                let failing = GuestDatabaseClient {
                    client: capnp_rpc::new_client(FailingGuestDatabase),
                };
                let err = failing
                    .execute_streamed(streamed_probe_request("broken-host"))
                    .await
                    .expect_err("a failed call");
                assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");
                assert!(err.message.contains("host exploded"), "{err}");
            })
            .await;
    }

    fn adapter_streamed_request(operation_id: &str) -> crate::host_envelope::AdapterExecuteRequest {
        crate::host_envelope::AdapterExecuteRequest::new(
            streamed_probe_request(operation_id),
            crate::host_envelope::GuestReceiptPersist::default(),
        )
    }

    /// `AdapterDatabaseSession.executeStreamed` carries an inline reply, a
    /// reply past one scalar as a `ByteSource`, and the adapter's error, and
    /// the host collects each under the streamed budget.
    #[tokio::test(flavor = "current_thread")]
    async fn adapter_session_streams_replies_over_the_vat() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let session = open_adapter_session(Arc::new(StreamingAdapterPlugin)).await;
                let caps = session.capabilities().await.expect("capabilities");
                let limits = crate::db_stream::ExecuteStreamLimits::from_capabilities(&caps);

                let small = session
                    .execute_streamed(adapter_streamed_request("stream-ok"))
                    .await
                    .expect("inline streamed reply");
                assert!(
                    matches!(
                        small.into_body(),
                        crate::db_stream::ExecuteStreamBody::Inline(_)
                    ),
                    "a reply within one scalar is the inline member"
                );
                let small = session
                    .execute_streamed(adapter_streamed_request("stream-ok"))
                    .await
                    .expect("inline streamed reply")
                    .collect(limits)
                    .await
                    .expect("decode inline frames");
                assert_eq!(small.operation_id, "stream-ok");
                assert_eq!(small.statements[0].rows.len(), 1);

                let big = session
                    .execute_streamed(adapter_streamed_request("stream-big"))
                    .await
                    .expect("streamed reply");
                assert!(
                    matches!(
                        big.into_body(),
                        crate::db_stream::ExecuteStreamBody::Reader(_)
                    ),
                    "a reply past one scalar arrives behind the ByteSource"
                );
                let big = session
                    .execute_streamed(adapter_streamed_request("stream-big"))
                    .await
                    .expect("streamed reply")
                    .collect(limits)
                    .await
                    .expect("decode streamed frames");
                assert_eq!(big.statements[0].rows.len(), 64);
                assert_eq!(
                    big.statements[0].rows[63].values[1],
                    crate::DbValue::Text("x".repeat(8_000))
                );

                let err = session
                    .execute_streamed(adapter_streamed_request("stream-fail"))
                    .await
                    .expect_err("the adapter's error is the err member");
                assert_eq!(err.code, PluginErrorCode::Conflict);
                assert!(err.message.contains("probe refused"), "{err}");
            })
            .await;
    }

    /// An adapter that keeps the default `executeStreamed` answers
    /// `unsupported` across the vat, which the host reads as "page inline".
    #[tokio::test(flavor = "current_thread")]
    async fn adapter_session_without_streaming_is_unsupported_over_the_vat() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let session = open_adapter_session(Arc::new(InlineOnlyAdapterPlugin)).await;
                let err = session
                    .execute_streamed(adapter_streamed_request("stream-ok"))
                    .await
                    .expect_err("default executeStreamed is unsupported");
                assert_eq!(err.code, PluginErrorCode::Unsupported);
                assert!(err.message.contains("executeStreamed"), "{err}");
            })
            .await;
    }

    struct SlowHandler;

    #[async_trait::async_trait(?Send)]
    impl JobRunner for SlowHandler {
        async fn job(&self, controller: JobController) -> Result<JobOutcome> {
            for _ in 0..200 {
                if controller.cancel.poll().await? {
                    return Ok(JobOutcome::Cancelled {
                        message: "fence lost".into(),
                    });
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            controller
                .output
                .put(
                    "from-a",
                    Box::pin(std::io::Cursor::new(b"attempt-a".to_vec())),
                    WriteOptions::default(),
                )
                .await?;
            Ok(JobOutcome::Completed {
                message: "committed".into(),
                bytes_copied: 9,
            })
        }
    }

    struct LeasePlugin {
        dest: Arc<MemDest>,
    }

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for LeasePlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "native_test".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![Entrypoint::Storage],
                    ..PluginCapabilities::default()
                },
                display_name: None,
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into(), FEATURE_STREAMS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
            Ok(Entrypoints {
                storage: Some(Box::new(DestClone(Arc::clone(&self.dest)))),
                job_runner: Some(Box::new(SlowHandler)),
                ..Entrypoints::default()
            })
        }
    }

    /// Guest that consumes the `jobs` queue and echoes each body back through
    /// its granted `NOTIFY` producer before answering.
    struct QueuePlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for QueuePlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "queue_test".into(),
                capabilities: PluginCapabilities {
                    bindings: vec!["NOTIFY".into()],
                    ..PluginCapabilities::default()
                },
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(
            &self,
            _invocation: Invocation,
            mut bindings: Bindings,
        ) -> Result<Entrypoints> {
            let notify = bindings
                .take_named_queue("NOTIFY")
                .ok_or_else(|| PluginError::internal("NOTIFY queue binding missing"))?;
            if notify.queue != "notify" {
                return Err(PluginError::internal(
                    "NOTIFY binding names the wrong queue",
                ));
            }
            Ok(Entrypoints {
                queue_consumer: Some(Box::new(QueueEcho {
                    notify: notify.producer,
                })),
                ..Entrypoints::default()
            })
        }
    }

    struct QueueEcho {
        notify: Box<dyn QueueProducer>,
    }

    #[async_trait::async_trait(?Send)]
    impl QueueConsumer for QueueEcho {
        async fn queue(&self, batch: crate::QueueBatch) -> Result<Vec<crate::QueueResult>> {
            if batch.queue != "jobs" {
                return Err(PluginError::internal("delivered from the wrong queue"));
            }
            let mut results = Vec::new();
            for message in batch.messages {
                self.notify
                    .send(crate::QueueSendMessage {
                        body: message.body.clone(),
                        content_type: message.content_type.clone(),
                        delay_seconds: message.attempts,
                    })
                    .await?;
                results.push(if message.body == b"retry" {
                    crate::QueueResult::Retry(crate::QueueRetry {
                        delay_seconds: 5,
                        reason: "echo retry".into(),
                    })
                } else {
                    crate::QueueResult::Ack
                });
            }
            Ok(results)
        }
    }

    /// Host-side producer double that records every send.
    struct RecordingProducer {
        sent: std::sync::Mutex<Vec<crate::QueueSendMessage>>,
    }

    #[async_trait::async_trait(?Send)]
    impl QueueProducer for RecordingProducer {
        async fn send(&self, message: crate::QueueSendMessage) -> Result<crate::QueueSendOk> {
            let id = format!("m{}", self.sent.lock().expect("sent").len());
            self.sent.lock().expect("sent").push(message);
            Ok(crate::QueueSendOk {
                message_ids: vec![id],
            })
        }

        async fn send_batch(
            &self,
            messages: Vec<crate::QueueSendMessage>,
            delay_seconds: u32,
        ) -> Result<crate::QueueSendOk> {
            let mut ids = Vec::new();
            for mut message in messages {
                if message.delay_seconds == 0 {
                    message.delay_seconds = delay_seconds;
                }
                ids.extend(self.send(message).await?.message_ids);
            }
            Ok(crate::QueueSendOk { message_ids: ids })
        }
    }

    /// Guest whose `scheduled` handler records each fire and fails one cron.
    struct CronPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for CronPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "cron_test".into(),
                capabilities: PluginCapabilities {
                    crons: vec!["*/30 * * * *".into()],
                    ..PluginCapabilities::default()
                },
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
            Ok(Entrypoints {
                scheduled_handler: Some(Box::new(CronEcho)),
                ..Entrypoints::default()
            })
        }
    }

    /// Accepts `*/30 * * * *` fires at a whole minute, rejects anything else.
    struct CronEcho;

    #[async_trait::async_trait(?Send)]
    impl ScheduledHandler for CronEcho {
        async fn scheduled(
            &self,
            controller: crate::ScheduledController,
            cancel: Box<dyn Cancellation>,
        ) -> Result<()> {
            if cancel.poll().await? {
                return Err(PluginError::cancelled("fire cancelled"));
            }
            if controller.cron != "*/30 * * * *" {
                return Err(PluginError::invalid_params(format!(
                    "unexpected cron {}",
                    controller.cron
                )));
            }
            if !controller.scheduled_time.is_multiple_of(60_000) || controller.fire_id.is_empty() {
                return Err(PluginError::internal("fire is not a whole minute"));
            }
            Ok(())
        }
    }

    #[test]
    fn scheduled_handler_round_trips_fires_and_errors() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let (client_r, server_w) = tokio::io::duplex(64 * 1024);
            let (server_r, client_w) = tokio::io::duplex(64 * 1024);
            tokio::task::spawn_local(async move {
                let _ = serve_plugin(Arc::new(CronPlugin), server_r, server_w, 64 * 1024).await;
            });
            let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let describe = client.describe().await.expect("describe");
            assert_eq!(describe.capabilities.crons, vec!["*/30 * * * *".to_owned()]);
            let opened = client
                .open(
                    &Invocation {
                        id: "cron".into(),
                        ..Invocation::default()
                    },
                    HostBindings::default(),
                )
                .await
                .expect("open");
            assert!(opened.queue_consumer.is_none());
            let handler = opened.scheduled_handler.expect("scheduledHandler");
            let fire = |cron: &str, at: u64| crate::ScheduledController {
                cron: cron.into(),
                scheduled_time: at,
                fire_id: "plugin_scheduled-1".into(),
                attempt: 1,
                deadline_unix_ms: at + 60_000,
            };
            let live = || -> Box<dyn Cancellation> { Box::new(NeverCancel) };
            handler
                .scheduled(fire("*/30 * * * *", 1_800_000), live())
                .await
                .expect("fire ok");
            let cancelled = handler
                .scheduled(
                    fire("*/30 * * * *", 1_800_000),
                    Box::new(TestCancel(Arc::new(AtomicBool::new(true)))),
                )
                .await
                .expect_err("the handler sees the host's cancel");
            assert_eq!(cancelled.code, crate::PluginErrorCode::Cancelled);
            let err = handler
                .scheduled(fire("0 0 * * *", 1_800_000), live())
                .await
                .expect_err("wrong cron");
            assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);
            let too_long = handler
                .scheduled(
                    fire(&"1".repeat(crate::MAX_CRON_BYTES as usize + 1), 0),
                    live(),
                )
                .await
                .expect_err("cron too long");
            assert_eq!(too_long.code, crate::PluginErrorCode::PayloadTooLarge);
        });
    }

    #[test]
    fn queue_consumer_and_producer_round_trip() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let (client_r, server_w) = tokio::io::duplex(64 * 1024);
            let (server_r, client_w) = tokio::io::duplex(64 * 1024);
            tokio::task::spawn_local(async move {
                let _ = serve_plugin(Arc::new(QueuePlugin), server_r, server_w, 64 * 1024).await;
            });
            let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let producer = Arc::new(RecordingProducer {
                sent: std::sync::Mutex::new(Vec::new()),
            });
            let opened = client
                .open(
                    &Invocation {
                        id: "queues".into(),
                        ..Invocation::default()
                    },
                    HostBindings {
                        queues: vec![(
                            "NOTIFY".into(),
                            "notify".into(),
                            Arc::clone(&producer) as Arc<dyn QueueProducer>,
                        )],
                        ..HostBindings::default()
                    },
                )
                .await
                .expect("open");
            assert!(opened.event_consumer.is_none());
            let consumer = opened.queue_consumer.expect("queueConsumer");
            let message = |id: &str, body: &[u8], attempts: u32| crate::QueueMessage {
                id: id.into(),
                timestamp_unix_ms: 7,
                body: body.to_vec(),
                content_type: "text".into(),
                attempts,
                source: "host".into(),
            };
            let results = consumer
                .queue(crate::QueueBatch {
                    queue: "jobs".into(),
                    messages: vec![message("a", b"hello", 1), message("b", b"retry", 2)],
                })
                .await
                .expect("queue batch");
            assert_eq!(
                results,
                vec![
                    crate::QueueResult::Ack,
                    crate::QueueResult::Retry(crate::QueueRetry {
                        delay_seconds: 5,
                        reason: "echo retry".into(),
                    }),
                ]
            );
            let sent = producer.sent.lock().expect("sent").clone();
            assert_eq!(sent.len(), 2, "the guest echoed every message");
            assert_eq!(sent[0].body, b"hello");
            assert_eq!(sent[0].content_type, "text");
            assert_eq!(sent[1].delay_seconds, 2, "attempts rode along as the delay");
            let err = consumer
                .queue(crate::QueueBatch {
                    queue: "other".into(),
                    messages: vec![message("c", b"x", 1)],
                })
                .await
                .expect_err("wrong queue is a guest error");
            assert!(err.to_string().contains("wrong queue"), "{err}");
        });
    }

    /// One stored row of [`MemoryKv`]: value, metadata, expiry.
    type MemoryKvRow = (Vec<u8>, String, u64);

    /// Host-side KV namespace fixture: an in-memory map that records calls.
    struct MemoryKv {
        rows: std::sync::Mutex<std::collections::BTreeMap<String, MemoryKvRow>>,
    }

    #[async_trait::async_trait(?Send)]
    impl KvNamespace for MemoryKv {
        async fn get(&self, key: String) -> Result<crate::KvGetOk> {
            let rows = self.rows.lock().expect("rows");
            Ok(match rows.get(&key) {
                Some((value, metadata, expiration)) => crate::KvGetOk {
                    found: true,
                    value: value.clone(),
                    metadata: metadata.clone(),
                    expiration_unix_ms: *expiration,
                },
                None => crate::KvGetOk::default(),
            })
        }

        async fn put(
            &self,
            key: String,
            value: Vec<u8>,
            options: crate::KvPutOptions,
        ) -> Result<crate::KvPutOk> {
            let expiration = if options.expiration_unix_ms > 0 {
                options.expiration_unix_ms
            } else if options.expiration_ttl_seconds > 0 {
                1_000 + options.expiration_ttl_seconds * 1_000
            } else {
                0
            };
            self.rows
                .lock()
                .expect("rows")
                .insert(key, (value, options.metadata, expiration));
            Ok(crate::KvPutOk {
                expiration_unix_ms: expiration,
            })
        }

        async fn delete(&self, key: String) -> Result<crate::KvDeleteOk> {
            let existed = self.rows.lock().expect("rows").remove(&key).is_some();
            Ok(crate::KvDeleteOk { existed })
        }

        async fn list(&self, options: crate::KvListOptions) -> Result<crate::KvListOk> {
            let rows = self.rows.lock().expect("rows");
            let keys = rows
                .iter()
                .filter(|(k, _)| k.starts_with(&options.prefix))
                .map(|(k, (_, metadata, expiration))| crate::KvListKey {
                    key: k.clone(),
                    metadata: metadata.clone(),
                    expiration_unix_ms: *expiration,
                })
                .collect();
            Ok(crate::KvListOk {
                keys,
                list_complete: true,
                cursor: String::new(),
            })
        }
    }

    /// Guest that exercises its granted `KV` binding from `open`.
    struct KvPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for KvPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "kv_test".into(),
                capabilities: PluginCapabilities {
                    bindings: vec!["KV".into()],
                    ..PluginCapabilities::default()
                },
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(
            &self,
            _invocation: Invocation,
            mut bindings: Bindings,
        ) -> Result<Entrypoints> {
            let kv = bindings
                .take_named_kv("KV")
                .ok_or_else(|| PluginError::internal("KV binding missing"))?;
            if kv.namespace != "cursors" {
                return Err(PluginError::internal(
                    "KV binding names the wrong namespace",
                ));
            }
            let missing = kv.kv.get("cursor".into()).await?;
            if missing.found {
                return Err(PluginError::internal("fresh namespace must be empty"));
            }
            let put = kv
                .kv
                .put(
                    "cursor".into(),
                    b"page-7".to_vec(),
                    crate::KvPutOptions {
                        expiration_ttl_seconds: 60,
                        metadata: r#"{"page":7}"#.into(),
                        ..crate::KvPutOptions::default()
                    },
                )
                .await?;
            if put.expiration_unix_ms != 61_000 {
                return Err(PluginError::internal("ttl did not round-trip"));
            }
            let got = kv.kv.get("cursor".into()).await?;
            if !got.found || got.value != b"page-7" || got.metadata != r#"{"page":7}"# {
                return Err(PluginError::internal("value did not round-trip"));
            }
            kv.kv
                .put(
                    "other".into(),
                    b"x".to_vec(),
                    crate::KvPutOptions::default(),
                )
                .await?;
            let page = kv
                .kv
                .list(crate::KvListOptions {
                    prefix: "cur".into(),
                    ..crate::KvListOptions::default()
                })
                .await?;
            if page.keys.len() != 1 || page.keys[0].key != "cursor" || !page.list_complete {
                return Err(PluginError::internal("list did not filter by prefix"));
            }
            let deleted = kv.kv.delete("other".into()).await?;
            let deleted_again = kv.kv.delete("other".into()).await?;
            if !deleted.existed || deleted_again.existed {
                return Err(PluginError::internal("delete did not report existence"));
            }
            let oversize = kv
                .kv
                .put(
                    "big".into(),
                    vec![0u8; MAX_KV_VALUE_BYTES as usize + 1],
                    crate::KvPutOptions::default(),
                )
                .await
                .expect_err("oversize value is refused before the host sees it");
            if oversize.code != crate::PluginErrorCode::PayloadTooLarge {
                return Err(PluginError::internal("oversize value had the wrong code"));
            }
            let empty = kv.kv.get(String::new()).await.expect_err("empty key");
            if empty.code != crate::PluginErrorCode::InvalidParams {
                return Err(PluginError::internal("empty key had the wrong code"));
            }
            Ok(Entrypoints::default())
        }
    }

    #[test]
    fn kv_namespace_round_trip() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let (client_r, server_w) = tokio::io::duplex(64 * 1024);
            let (server_r, client_w) = tokio::io::duplex(64 * 1024);
            tokio::task::spawn_local(async move {
                let _ = serve_plugin(Arc::new(KvPlugin), server_r, server_w, 64 * 1024).await;
            });
            let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let kv = Arc::new(MemoryKv {
                rows: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            });
            client
                .open(
                    &Invocation {
                        id: "kv".into(),
                        ..Invocation::default()
                    },
                    HostBindings {
                        kv: vec![(
                            "KV".into(),
                            "cursors".into(),
                            Arc::clone(&kv) as Arc<dyn KvNamespace>,
                        )],
                        ..HostBindings::default()
                    },
                )
                .await
                .expect("open exercises the KV binding end to end");
            let rows = kv.rows.lock().expect("rows").clone();
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(rows["cursor"].0, b"page-7");
            assert!(
                !rows.contains_key("big"),
                "oversize put never reached the host"
            );
        });
    }

    struct EventPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for EventPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "event_test".into(),
                capabilities: PluginCapabilities {
                    consumes: vec![EventConsumerSpec {
                        event_type: "book_acquired".into(),
                        schema_versions: vec![1],
                        supports_suspend: false,
                    }],
                    ..PluginCapabilities::default()
                },
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
            Ok(Entrypoints {
                event_consumer: Some(Box::new(EventIntegration)),
                remote_library: Some(Box::new(EventIntegration)),
                ..Entrypoints::default()
            })
        }
    }

    struct EventIntegration;

    #[async_trait::async_trait(?Send)]
    impl RemoteLibrary for EventIntegration {
        async fn health(&self) -> Result<HealthOk> {
            Ok(HealthOk {
                ok: true,
                detail: "event test".into(),
            })
        }
    }

    #[async_trait::async_trait(?Send)]
    impl EventConsumer for EventIntegration {
        async fn event(&self, batch: Vec<DomainEvent>) -> Result<Vec<EventResult>> {
            Ok(batch.into_iter().map(event_result_for).collect())
        }
    }

    fn event_result_for(event: DomainEvent) -> EventResult {
        match event.event_type.as_str() {
            "test_retry" => EventResult::Retry {
                retry_at_unix_ms: 9,
                reason: "retry".into(),
            },
            "test_reject" => EventResult::Reject {
                reason: "reject".into(),
            },
            "test_dead_letter" => EventResult::DeadLetter {
                reason: "dead".into(),
            },
            "test_suspend" => EventResult::Suspended {
                checkpoint_json: r#"{"n":1}"#.into(),
                checkpoint_schema_version: 1,
                wake_at_unix_ms: 3,
                wake_on_event_type: String::new(),
                wake_on_filter_json: String::new(),
            },
            "test_suspend_huge" => EventResult::Suspended {
                checkpoint_json: "x".repeat(MAX_CHECKPOINT_BYTES as usize + 1),
                checkpoint_schema_version: 1,
                wake_at_unix_ms: 3,
                wake_on_event_type: String::new(),
                wake_on_filter_json: String::new(),
            },
            _ => EventResult::Ack,
        }
    }

    /// Opens the guest with default bindings, panicking when `open` fails.
    async fn open_default(client: &PluginClient) -> OpenedEntrypoints {
        client
            .open(&Invocation::default(), HostBindings::default())
            .await
            .expect("open")
    }

    /// Delivers a single-event batch and returns its one result.
    async fn deliver(consumer: &EventConsumerClient, event: DomainEvent) -> Result<EventResult> {
        let mut results = consumer.event(vec![event]).await?;
        assert_eq!(results.len(), 1);
        Ok(results.pop().expect("one result"))
    }

    fn sample_event(event_type: &str) -> DomainEvent {
        DomainEvent {
            event_id: "e1".into(),
            event_type: event_type.into(),
            schema_version: 1,
            occurred_at_unix_ms: 1,
            deduplication_key: "k".into(),
            delivery_attempt: 1,
            payload: b"{}".to_vec(),
            ..DomainEvent::default()
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn event_result_roundtrip_all_variants_and_oversized_payload() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                tokio::task::spawn_local(async move {
                    let _ =
                        serve_plugin(Arc::new(EventPlugin), server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let opened = open_default(&client).await;
                let remote = opened.remote_library.expect("remoteLibrary");
                assert!(remote.health().await.expect("health").ok);
                let unsupported = remote
                    .poll_events(crate::EventPollParams { ack_follows: true })
                    .await
                    .expect_err("the default pollEvents is unsupported");
                assert!(
                    unsupported.message.contains("pollEvents"),
                    "{unsupported:?}"
                );
                remote
                    .ack_events(crate::EventAckParams {
                        external_user_ids: vec!["u1".into()],
                    })
                    .await
                    .expect("the default ackEvents accepts and does nothing");
                let unsupported = remote
                    .listening_sessions(crate::ListeningSessionsParams::default())
                    .await
                    .expect_err("the default listeningSessions is unsupported");
                assert_eq!(unsupported.code, crate::PluginErrorCode::Unsupported);
                let consumer = opened.event_consumer.expect("eventConsumer");
                assert_eq!(
                    deliver(&consumer, sample_event("book_acquired"))
                        .await
                        .unwrap(),
                    EventResult::Ack
                );
                assert_eq!(
                    consumer
                        .event(vec![
                            sample_event("book_acquired"),
                            sample_event("test_reject"),
                        ])
                        .await
                        .unwrap(),
                    vec![
                        EventResult::Ack,
                        EventResult::Reject {
                            reason: "reject".into(),
                        },
                    ]
                );
                assert_eq!(
                    deliver(&consumer, sample_event("test_retry"))
                        .await
                        .unwrap(),
                    EventResult::Retry {
                        retry_at_unix_ms: 9,
                        reason: "retry".into(),
                    }
                );
                assert_eq!(
                    deliver(&consumer, sample_event("test_reject"))
                        .await
                        .unwrap(),
                    EventResult::Reject {
                        reason: "reject".into(),
                    }
                );
                assert_eq!(
                    deliver(&consumer, sample_event("test_dead_letter"))
                        .await
                        .unwrap(),
                    EventResult::DeadLetter {
                        reason: "dead".into(),
                    }
                );
                assert_eq!(
                    deliver(&consumer, sample_event("test_suspend"))
                        .await
                        .unwrap(),
                    EventResult::Suspended {
                        checkpoint_json: r#"{"n":1}"#.into(),
                        checkpoint_schema_version: 1,
                        wake_at_unix_ms: 3,
                        wake_on_event_type: String::new(),
                        wake_on_filter_json: String::new(),
                    }
                );
                let mut oversized = sample_event("book_acquired");
                oversized.payload = vec![0; MAX_EVENT_PAYLOAD_BYTES as usize + 1];
                let err = deliver(&consumer, oversized).await.unwrap_err();
                assert_eq!(err.code, crate::PluginErrorCode::PayloadTooLarge);
                let err = deliver(&consumer, sample_event("test_suspend_huge"))
                    .await
                    .unwrap_err();
                assert_eq!(err.code, crate::PluginErrorCode::PayloadTooLarge);
                let too_many = (0..=MAX_LIST_PAGE)
                    .map(|_| sample_event("book_acquired"))
                    .collect::<Vec<_>>();
                let err = consumer.event(too_many).await.unwrap_err();
                assert_eq!(err.code, crate::PluginErrorCode::PayloadTooLarge);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn oidc_clients_roundtrip() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: None,
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let opened = open_default(&client).await;
                assert!(opened.storage.is_some(), "storage exported");
                assert!(opened.storefront.is_none(), "storefront not exported");
                assert!(opened.job_runner.is_none(), "jobRunner not exported");
                let clients = opened.oidc.expect("oidc").clients().await.expect("clients");
                assert_eq!(clients.len(), 1);
                assert_eq!(clients[0].client_id, "abs");
                assert_eq!(clients[0].callback_path, "/auth/openid/callback");
                assert_eq!(
                    clients[0].origin_config_key,
                    "integrations.audiobookshelf.base_url"
                );
                assert_eq!(clients[0].scopes_or_default(), vec!["openid", "profile"]);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn metadata_provider_roundtrip() {
        use crate::{Identifier, IdentifierScheme};
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: None,
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let opened = open_default(&client).await;
                let metadata = opened.metadata.expect("metadata exported");

                let health = metadata.health().await.expect("health");
                assert!(health.ok);

                let isbn = Identifier {
                    scheme: IdentifierScheme::Isbn,
                    value: "9780441172719".into(),
                    marketplace: None,
                };
                let other_isbn = Identifier {
                    value: "9780441013593".into(),
                    ..isbn.clone()
                };
                let records = metadata
                    .lookup(MetadataLookupParams {
                        identifiers: vec![isbn.clone(), other_isbn],
                        limit: Some(1),
                        ..MetadataLookupParams::default()
                    })
                    .await
                    .expect("lookup");
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].title, "Dune");
                assert_eq!(records[0].media_kind, crate::MediaKind::Print);
                assert_eq!(records[0].identifiers, vec![isbn]);
                assert_eq!(records[0].credits[0].name, "Frank Herbert");

                let err = metadata
                    .lookup(MetadataLookupParams::default())
                    .await
                    .expect_err("empty identifiers are refused");
                assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);

                let found = metadata
                    .search(MetadataSearchParams {
                        title: "Dune".into(),
                        author: Some("Herbert".into()),
                        language: Some("en".into()),
                        marketplace: Some("uk".into()),
                        limit: Some(5),
                        credential: Default::default(),
                    })
                    .await
                    .expect("search");
                assert_eq!(found[0].title, "Dune / Herbert");
                // Every optional param crosses the wire: the provider echoes them.
                assert_eq!(found[0].language.as_deref(), Some("en"));
                assert_eq!(found[0].url.as_deref(), Some("uk"));
                assert_eq!(found[0].length_minutes, Some(5));

                let asin = |value: &str| MetadataChaptersParams {
                    identifiers: vec![Identifier {
                        scheme: IdentifierScheme::Asin,
                        value: value.into(),
                        marketplace: Some("us".into()),
                    }],
                    marketplace: Some("us".into()),
                    credential: Default::default(),
                };
                let chapters = metadata
                    .chapters(asin("B002V1OF70"))
                    .await
                    .expect("chapters");
                assert!(chapters.found && chapters.accurate);
                assert_eq!(chapters.chapters[0].title, "Opening Credits (us)");
                assert_eq!(chapters.chapters[0].length_ms, Some(2_000));
                let missing = metadata
                    .chapters(asin("B000000000"))
                    .await
                    .expect("chapters");
                assert!(!missing.found);
                assert!(missing.chapters.is_empty());
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn metadata_provider_defaults_are_unsupported() {
        struct Bare;
        impl MetadataProvider for Bare {}
        let bare = Bare;
        assert!(bare.health().await.expect("health").ok);
        for err in [
            bare.lookup(MetadataLookupParams::default())
                .await
                .expect_err("lookup"),
            bare.search(MetadataSearchParams::default())
                .await
                .expect_err("search"),
        ] {
            assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
        }
        let err = bare
            .chapters(MetadataChaptersParams::default())
            .await
            .expect_err("chapters");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);

        // The same defaults through a local capability and the typed client.
        let client = MetadataProviderClient::new(capnp_rpc::new_client(MetadataProviderServer {
            inner: Arc::new(Bare),
        }));
        assert!(client.health().await.expect("health over capnp").ok);
        let err = client
            .lookup(MetadataLookupParams::default())
            .await
            .expect_err("lookup over capnp");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
    }

    /// Dialect plugin that echoes the file name as the title, and answers
    /// `bad` with a record the host must refuse.
    struct TestFiles;

    #[async_trait::async_trait(?Send)]
    impl MetadataFiles for TestFiles {
        async fn parse(
            &self,
            params: crate::MetadataFileParseParams,
        ) -> Result<crate::MetadataFileParsed> {
            let title = if params.dialect == "bad" {
                "two\nlines".to_string()
            } else {
                format!("{}:{}", params.file_name, params.bytes.len())
            };
            Ok(crate::MetadataFileParsed {
                record: crate::MetadataFileRecord {
                    present: vec![crate::MetadataField::Title],
                    title: Some(title),
                    ..crate::MetadataFileRecord::default()
                },
            })
        }

        async fn render(
            &self,
            params: crate::MetadataFileRenderParams,
        ) -> Result<crate::MetadataFileRendered> {
            if params.dialect == "bad" {
                return Ok(crate::MetadataFileRendered {
                    bytes: vec![
                        b' ';
                        usize::try_from(crate::MAX_METADATA_FILE_BYTES).expect("cap") + 1
                    ],
                });
            }
            let mut bytes = params.existing;
            bytes.extend_from_slice(params.record.title.unwrap_or_default().as_bytes());
            Ok(crate::MetadataFileRendered { bytes })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn metadata_files_roundtrip_and_checks() {
        let client = MetadataFilesClient::new(capnp_rpc::new_client(MetadataFilesServer {
            inner: Arc::new(TestFiles),
        }));
        assert!(client.health().await.expect("health").ok);
        let parse = |dialect: &str, file_name: &str| crate::MetadataFileParseParams {
            dialect: dialect.into(),
            file_name: file_name.into(),
            bytes: b"{}".to_vec(),
        };
        let parsed = client
            .parse(parse("abs_metadata_json", "metadata.json"))
            .await
            .expect("parse");
        assert_eq!(parsed.record.title.as_deref(), Some("metadata.json:2"));
        let err = client
            .parse(parse("bad", "metadata.json"))
            .await
            .expect_err("a record outside the rules");
        assert_eq!(err.code, crate::PluginErrorCode::Internal);
        let err = client
            .parse(parse("abs_metadata_json", "../metadata.json"))
            .await
            .expect_err("a path is not a file name");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);

        let render = |dialect: &str| crate::MetadataFileRenderParams {
            dialect: dialect.into(),
            record: crate::MetadataFileRecord {
                present: vec![crate::MetadataField::Title],
                title: Some("Dune".into()),
                ..crate::MetadataFileRecord::default()
            },
            fields: vec![crate::MetadataField::Title],
            existing: b"old:".to_vec(),
            audio_files: vec![crate::MetadataAudioFile {
                name: "book.m4b".into(),
                duration_ms: 1_000,
            }],
        };
        let rendered = client.render(render("opf")).await.expect("render");
        assert_eq!(rendered.bytes, b"old:Dune");
        let err = client
            .render(render("bad"))
            .await
            .expect_err("a file over the cap");
        assert_eq!(err.code, crate::PluginErrorCode::Internal);
        let mut twice = render("opf");
        twice.fields.push(crate::MetadataField::Title);
        let err = client.render(twice).await.expect_err("a field twice");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn metadata_files_defaults_are_unsupported() {
        struct Bare;
        impl MetadataFiles for Bare {}
        let client = MetadataFilesClient::new(capnp_rpc::new_client(MetadataFilesServer {
            inner: Arc::new(Bare),
        }));
        assert!(client.health().await.expect("health").ok);
        let err = client
            .parse(crate::MetadataFileParseParams {
                dialect: "opf".into(),
                file_name: "a.opf".into(),
                bytes: Vec::new(),
            })
            .await
            .expect_err("parse");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
        let err = client
            .render(crate::MetadataFileRenderParams {
                dialect: "opf".into(),
                ..crate::MetadataFileRenderParams::default()
            })
            .await
            .expect_err("render");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
    }

    /// Notifier that records the destination and answers by destination
    /// id: `limited` is rate limited, `bad_label` validates to a label with
    /// a line break.
    struct TestNotifier;

    #[async_trait::async_trait(?Send)]
    impl Notifier for TestNotifier {
        async fn send(&self, params: crate::NotifySendParams) -> Result<crate::NotifySent> {
            if params.destination.destination_id == "limited" {
                return Err(PluginError::rate_limited(
                    "slow down",
                    Some(std::time::Duration::from_secs(3)),
                ));
            }
            Ok(crate::NotifySent {
                provider_id: Some(format!("sent:{}", params.message.title)),
                place: Some("chat:room:1".into()),
                state: crate::NotifySendState::Delivered,
                message_id: Some("<n_1@example.com>".into()),
                recipients: params
                    .recipients
                    .into_iter()
                    .map(|recipient| crate::NotifyRecipientResult {
                        recipient,
                        state: crate::NotifySendState::Rejected,
                        ..crate::NotifyRecipientResult::default()
                    })
                    .collect(),
            })
        }

        async fn validate_destination(
            &self,
            params: crate::NotifyValidateParams,
        ) -> Result<crate::NotifyValidated> {
            let label = if params.address_json.contains("bad_label") {
                "two\nlines".to_string()
            } else {
                "a***".to_string()
            };
            Ok(crate::NotifyValidated {
                address_json: params.address_json.to_lowercase(),
                label: Some(label),
            })
        }
    }

    fn notify_params(destination_id: &str) -> crate::NotifySendParams {
        crate::NotifySendParams {
            message: crate::NotificationMessage {
                notification_id: "n_1".into(),
                notification_type: "job_failed".into(),
                title: "Job failed".into(),
                text: "Scan failed".into(),
                ..crate::NotificationMessage::default()
            },
            destination: crate::NotifyDestination {
                kind: crate::NotifyDestinationKind::Channel,
                destination_id: destination_id.into(),
                address_json: String::new(),
            },
            theme: crate::MessageTheme::default(),
            recipients: Vec::new(),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn notifier_roundtrip_and_checks() {
        let client = NotifierClient::new(capnp_rpc::new_client(NotifierServer {
            inner: Arc::new(TestNotifier),
        }));
        assert!(client.health().await.expect("health").ok);
        let sent = client.send(notify_params("d_1")).await.expect("send");
        assert_eq!(sent.provider_id.as_deref(), Some("sent:Job failed"));
        assert_eq!(sent.place.as_deref(), Some("chat:room:1"));
        assert_eq!(sent.state, crate::NotifySendState::Delivered);
        assert_eq!(sent.message_id.as_deref(), Some("<n_1@example.com>"));
        assert!(sent.recipients.is_empty());
        let mut some = notify_params("d_1");
        some.recipients = vec!["k1".into()];
        let sent = client.send(some.clone()).await.expect("send to one");
        assert_eq!(sent.recipients.len(), 1);
        assert_eq!(sent.recipients[0].recipient, "k1");
        assert_eq!(
            sent.recipients[0].state,
            crate::NotifySendState::Rejected,
            "a recipient's state survives the wire"
        );
        some.recipients.push("k1".into());
        let err = client.send(some).await.expect_err("one recipient twice");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);
        let err = client
            .send(notify_params("limited"))
            .await
            .expect_err("rate limited");
        assert_eq!(err.code, crate::PluginErrorCode::RateLimited);
        assert_eq!(
            err.retry_after(),
            Some(std::time::Duration::from_secs(3)),
            "Retry-After survives the wire"
        );
        let mut bad = notify_params("d_1");
        bad.message.title = String::new();
        let err = client.send(bad).await.expect_err("blank title");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);

        let validated = client
            .validate_destination(crate::NotifyValidateParams {
                address_json: r#"{"email":"A@Example.com"}"#.into(),
            })
            .await
            .expect("validate");
        assert_eq!(validated.address_json, r#"{"email":"a@example.com"}"#);
        let err = client
            .validate_destination(crate::NotifyValidateParams {
                address_json: r#"{"email":"bad_label"}"#.into(),
            })
            .await
            .expect_err("label with a line break");
        assert_eq!(err.code, crate::PluginErrorCode::Internal);
        let err = client
            .validate_destination(crate::NotifyValidateParams {
                address_json: "[1]".into(),
            })
            .await
            .expect_err("not an object");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn notifier_defaults() {
        struct Bare;
        impl Notifier for Bare {}
        let client = NotifierClient::new(capnp_rpc::new_client(NotifierServer {
            inner: Arc::new(Bare),
        }));
        let err = client.send(notify_params("d_1")).await.expect_err("send");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
        let validated = client
            .validate_destination(crate::NotifyValidateParams {
                address_json: r#"{"to":"x"}"#.into(),
            })
            .await
            .expect("default accepts");
        assert_eq!(validated.address_json, r#"{"to":"x"}"#);
    }

    /// Host raiser that counts raises and names each by its type.
    struct CountingRaiser(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait(?Send)]
    impl NotificationRaiser for CountingRaiser {
        async fn raise(&self, params: crate::NotifyRaiseParams) -> Result<crate::NotifyRaised> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(crate::NotifyRaised {
                notification_id: format!("n:{}", params.notification_type),
            })
        }

        async fn report(&self, params: crate::NotifyReportParams) -> Result<crate::NotifyReported> {
            Ok(crate::NotifyReported {
                recorded: 1,
                ignored: 0,
                unmatched: params
                    .reports
                    .into_iter()
                    .skip(1)
                    .map(|report| report.event_id)
                    .collect(),
            })
        }
    }

    /// One delivery report about message `m_1`.
    fn report(event_id: &str) -> crate::NotifyDeliveryReport {
        crate::NotifyDeliveryReport {
            event_id: event_id.into(),
            message: "m_1".into(),
            ..crate::NotifyDeliveryReport::default()
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn reports_are_checked_on_both_sides() {
        let server = || {
            capnp_rpc::new_client(NotificationRaiserServer {
                inner: Arc::new(CountingRaiser(std::sync::atomic::AtomicUsize::new(0))),
            })
        };
        let client = NotificationRaiserClient::new(server());
        let reported = client
            .report(crate::NotifyReportParams {
                reports: vec![report("e_1"), report("e_2")],
            })
            .await
            .expect("report");
        assert_eq!(reported.recorded, 1);
        assert_eq!(reported.unmatched, ["e_2"]);
        let err = client
            .report(crate::NotifyReportParams::default())
            .await
            .expect_err("no report");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);

        // A guest that skips the client check still meets the server's.
        let raw: notification_raiser_capnp::Client = server();
        let mut req = raw.report_request();
        crate::generated::write_notify_report_params(
            req.get().init_params(),
            &crate::NotifyReportParams {
                reports: vec![report("two\nlines")],
            },
        )
        .expect("write");
        let reply = req.send().promise.await.expect("reply");
        let outcome = crate::generated::read_notify_report_reply(
            reply.get().expect("get").get_result().expect("result"),
        )
        .expect("read");
        assert_eq!(
            outcome.expect_err("bad event id").code,
            crate::PluginErrorCode::InvalidParams
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_raiser_takes_no_reports_by_default() {
        struct Bare;
        #[async_trait::async_trait(?Send)]
        impl NotificationRaiser for Bare {
            async fn raise(&self, _: crate::NotifyRaiseParams) -> Result<crate::NotifyRaised> {
                Ok(crate::NotifyRaised::default())
            }
        }
        let client =
            NotificationRaiserClient::new(capnp_rpc::new_client(NotificationRaiserServer {
                inner: Arc::new(Bare),
            }));
        let err = client
            .report(crate::NotifyReportParams {
                reports: vec![report("e_1")],
            })
            .await
            .expect_err("unsupported");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn raises_are_checked_on_both_sides() {
        let raiser = Arc::new(CountingRaiser(std::sync::atomic::AtomicUsize::new(0)));
        let client =
            NotificationRaiserClient::new(capnp_rpc::new_client(NotificationRaiserServer {
                inner: raiser.clone(),
            }));
        let raised = client
            .raise(crate::NotifyRaiseParams {
                notification_type: "sync_failed".into(),
                ..crate::NotifyRaiseParams::default()
            })
            .await
            .expect("raise");
        assert_eq!(raised.notification_id, "n:sync_failed");
        let err = client
            .raise(crate::NotifyRaiseParams {
                notification_type: "host:job_failed".into(),
                ..crate::NotifyRaiseParams::default()
            })
            .await
            .expect_err("qualified type");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);

        // A guest that skips the client check still meets the server's.
        let raw: notification_raiser_capnp::Client =
            capnp_rpc::new_client(NotificationRaiserServer {
                inner: raiser.clone(),
            });
        let mut req = raw.raise_request();
        crate::generated::write_notify_raise_params(
            req.get().init_params(),
            &crate::NotifyRaiseParams {
                notification_type: "sync_failed".into(),
                link_path: Some("https://evil.example".into()),
                ..crate::NotifyRaiseParams::default()
            },
        )
        .expect("write");
        let reply = req.send().promise.await.expect("reply");
        let outcome = crate::generated::read_notify_raise_reply(
            reply.get().expect("get").get_result().expect("result"),
        )
        .expect("read");
        assert_eq!(
            outcome.expect_err("bad path").code,
            crate::PluginErrorCode::InvalidParams
        );
        assert_eq!(raiser.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// Plugin whose notifier raises a `relayed` notification on its
    /// `NOTIFY` binding for every send, so one call exercises both the
    /// entrypoint and the binding over a plugin connection.
    struct RelayPlugin;

    /// Notifier holding the `NOTIFY` binding it was opened with.
    struct RelayNotifier(Box<dyn NotificationRaiser>);

    #[async_trait::async_trait(?Send)]
    impl Notifier for RelayNotifier {
        async fn send(&self, _params: crate::NotifySendParams) -> Result<crate::NotifySent> {
            let raised = self
                .0
                .raise(crate::NotifyRaiseParams {
                    notification_type: "relayed".into(),
                    ..crate::NotifyRaiseParams::default()
                })
                .await?;
            Ok(crate::NotifySent {
                provider_id: Some(raised.notification_id),
                ..crate::NotifySent::default()
            })
        }
    }

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for RelayPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "relay_test".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![Entrypoint::Notifier],
                    ..PluginCapabilities::default()
                },
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(
            &self,
            _invocation: Invocation,
            mut bindings: Bindings,
        ) -> Result<Entrypoints> {
            let notify = bindings
                .notify
                .take()
                .ok_or_else(|| PluginError::internal("NOTIFY was not granted"))?;
            Ok(Entrypoints {
                notifier: Some(Box::new(RelayNotifier(notify))),
                ..Entrypoints::default()
            })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn notifier_and_notify_binding_cross_the_plugin_connection() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                tokio::task::spawn_local(async move {
                    let _ =
                        serve_plugin(Arc::new(RelayPlugin), server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let raiser = Arc::new(CountingRaiser(std::sync::atomic::AtomicUsize::new(0)));
                let bindings = HostBindings {
                    notify: Some(raiser.clone()),
                    ..HostBindings::default()
                };
                let opened = client
                    .open(&Invocation::default(), bindings)
                    .await
                    .expect("open");
                let notifier = opened.notifier.expect("notifier exported");
                let sent = notifier.send(notify_params("d_1")).await.expect("send");
                assert_eq!(sent.provider_id.as_deref(), Some("n:relayed"));
                assert_eq!(raiser.0.load(std::sync::atomic::Ordering::SeqCst), 1);

                let err = client
                    .open(&Invocation::default(), HostBindings::default())
                    .await
                    .err()
                    .expect("NOTIFY is null when not granted");
                assert_eq!(err.code, crate::PluginErrorCode::Internal);
            })
            .await;
    }

    /// A text-embedding run of `model` on one document.
    fn ai_run_params(model: &str) -> crate::AiRunParams {
        crate::AiRunParams {
            model: model.into(),
            input: crate::AiInput {
                text_embeddings: crate::AiTextEmbeddingsInput {
                    texts: vec![crate::AiEmbedText {
                        text: "A detective in Victorian London".into(),
                        role: crate::AiTextRole::Document,
                    }],
                },
                speech_to_text: Default::default(),
            },
        }
    }

    /// One two-number vector under revision `rev-1`, naming `model`.
    fn ai_run_ok(model: Option<&str>) -> crate::AiRunOk {
        crate::AiRunOk {
            output: crate::AiOutput {
                text_embeddings: crate::AiTextEmbeddingsOutput {
                    dimensions: 2,
                    vectors: crate::ai::pack_embedding_vectors(&[vec![0.5, -0.25]]),
                    revision: "rev-1".into(),
                    fallbacks: vec![0],
                },
                speech_to_text: Default::default(),
            },
            model: model.map(str::to_owned),
        }
    }

    /// Model plugin serving `tiny`; with a binding it runs every other
    /// model as `@other/model` on the host.
    struct TestModels(Option<Box<dyn AiRunner>>);

    #[async_trait::async_trait(?Send)]
    impl AiModels for TestModels {
        async fn models(&self) -> Result<crate::AiModelList> {
            Ok(crate::AiModelList {
                models: vec![crate::AiModel {
                    model_id: "tiny".into(),
                    task: crate::AiTask::TextEmbeddings,
                    revision: "rev-1".into(),
                    dimensions: Some(2),
                    max_tokens: Some(16),
                    languages: vec!["en".into()],
                    max_audio_ms: None,
                    word_times: false,
                }],
            })
        }

        async fn run(&self, params: crate::AiRunParams) -> Result<crate::AiRunOk> {
            if params.model == "tiny" {
                return Ok(ai_run_ok(None));
            }
            match &self.0 {
                Some(runner) => {
                    runner
                        .run(crate::AiRunParams {
                            model: "@other/model".into(),
                            ..params
                        })
                        .await
                }
                None => Err(PluginError::not_found(format!("no model {}", params.model))),
            }
        }
    }

    /// Host runner that counts runs and answers under the model's name.
    struct CountingRunner(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait(?Send)]
    impl AiRunner for CountingRunner {
        async fn run(&self, params: crate::AiRunParams) -> Result<crate::AiRunOk> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(ai_run_ok(Some(&params.model)))
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ai_models_roundtrip_and_defaults() {
        let client = AiModelsClient::new(capnp_rpc::new_client(AiModelsServer {
            inner: Arc::new(TestModels(None)),
        }));
        assert!(client.health().await.expect("health").ok);
        let listed = client.models().await.expect("models");
        assert_eq!(listed.models.len(), 1);
        assert_eq!(listed.models[0].model_id, "tiny");
        assert_eq!(listed.models[0].dimensions, Some(2));
        assert_eq!(listed.models[0].languages, vec!["en".to_string()]);
        let ran = client.run(ai_run_params("tiny")).await.expect("run");
        assert_eq!(ran, ai_run_ok(None));
        let err = client
            .run(ai_run_params("other"))
            .await
            .expect_err("unknown model");
        assert_eq!(err.code, crate::PluginErrorCode::NotFound);

        struct Bare;
        impl AiModels for Bare {}
        let bare = AiModelsClient::new(capnp_rpc::new_client(AiModelsServer {
            inner: Arc::new(Bare),
        }));
        assert!(bare.models().await.expect("models").models.is_empty());
        let err = bare.run(ai_run_params("tiny")).await.expect_err("run");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_ai_binding_checks_a_run_before_the_host_sees_it() {
        let runner = Arc::new(CountingRunner(std::sync::atomic::AtomicUsize::new(0)));
        let client = AiRunnerClient::new(capnp_rpc::new_client(AiRunnerServer {
            inner: runner.clone(),
        }));
        let ran = client
            .run(ai_run_params("@embedder/tiny"))
            .await
            .expect("named model");
        assert_eq!(ran.model.as_deref(), Some("@embedder/tiny"));
        client
            .run(ai_run_params("@library/text-embeddings"))
            .await
            .expect("task alias");
        assert_eq!(runner.0.load(std::sync::atomic::Ordering::SeqCst), 2);

        for model in ["tiny", "@Embedder/tiny", "@library/transcription"] {
            let err = client
                .run(ai_run_params(model))
                .await
                .expect_err("malformed model name");
            assert_eq!(err.code, crate::PluginErrorCode::InvalidParams, "{model}");
        }
        let mut empty = ai_run_params("@embedder/tiny");
        empty.input.text_embeddings.texts.clear();
        let err = client.run(empty).await.expect_err("no texts");
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);
        assert_eq!(
            runner.0.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "a refused run never reaches the host"
        );
    }

    /// Plugin exporting [`TestModels`] with whatever `AI` binding it was
    /// opened with.
    struct ModelPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for ModelPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "model_test".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![Entrypoint::Ai],
                    ..PluginCapabilities::default()
                },
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(
            &self,
            _invocation: Invocation,
            mut bindings: Bindings,
        ) -> Result<Entrypoints> {
            Ok(Entrypoints {
                ai: Some(Box::new(TestModels(bindings.ai.take()))),
                ..Entrypoints::default()
            })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ai_models_and_the_ai_binding_cross_the_plugin_connection() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                tokio::task::spawn_local(async move {
                    let _ =
                        serve_plugin(Arc::new(ModelPlugin), server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let runner = Arc::new(CountingRunner(std::sync::atomic::AtomicUsize::new(0)));
                let opened = client
                    .open(
                        &Invocation::default(),
                        HostBindings {
                            ai: Some(runner.clone()),
                            ..HostBindings::default()
                        },
                    )
                    .await
                    .expect("open");
                let models = opened.ai.expect("ai exported");
                assert_eq!(models.models().await.expect("models").models.len(), 1);
                let own = models.run(ai_run_params("tiny")).await.expect("own model");
                assert_eq!(own.model, None);
                let relayed = models
                    .run(ai_run_params("relay"))
                    .await
                    .expect("relayed through AI");
                assert_eq!(relayed.model.as_deref(), Some("@other/model"));
                assert_eq!(runner.0.load(std::sync::atomic::Ordering::SeqCst), 1);

                let opened = client
                    .open(&Invocation::default(), HostBindings::default())
                    .await
                    .expect("open without AI");
                let err = opened
                    .ai
                    .expect("ai exported")
                    .run(ai_run_params("relay"))
                    .await
                    .expect_err("AI is absent when not granted");
                assert_eq!(err.code, crate::PluginErrorCode::NotFound);
            })
            .await;
    }

    /// Media downloader that stores each URL's own text as its body, except
    /// URLs containing `missing`, which fail.
    struct TestCovers;

    #[async_trait::async_trait(?Send)]
    impl MediaDownloader for TestCovers {
        async fn download_media(
            &self,
            params: MediaDownloadParams,
            sink: Box<dyn Destination>,
        ) -> Result<Vec<DownloadResult>> {
            let mut images = Vec::new();
            for (index, url) in params.urls.iter().enumerate() {
                if url.contains("missing") {
                    images.push(DownloadResult {
                        url: url.clone(),
                        error: Some("HTTP 404".into()),
                        ..DownloadResult::default()
                    });
                    continue;
                }
                let body = url.as_bytes().to_vec();
                sink.put(
                    &index.to_string(),
                    Box::pin(std::io::Cursor::new(body)),
                    WriteOptions::default(),
                )
                .await?;
                images.push(DownloadResult {
                    url: url.clone(),
                    stored: true,
                    content_type: Some("image/jpeg".into()),
                    ..DownloadResult::default()
                });
            }
            Ok(images)
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn media_downloader_roundtrip_streams_bodies_into_the_sink() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: None,
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let opened = open_default(&client).await;
                let covers = opened.media_download.expect("covers exported");
                assert!(covers.health().await.expect("health").ok);
                let files = opened.metadata_files.expect("metadataFiles exported");
                let parsed = files
                    .parse(crate::MetadataFileParseParams {
                        dialect: "opf".into(),
                        file_name: "book.opf".into(),
                        bytes: b"<package/>".to_vec(),
                    })
                    .await
                    .expect("parse over the plugin connection");
                assert_eq!(parsed.record.title.as_deref(), Some("book.opf:10"));

                let sink = Arc::new(MemDest {
                    store: Mutex::new(HashMap::new()),
                });
                let urls = vec![
                    "https://img.example/a.jpg".to_string(),
                    "https://img.example/missing.jpg".to_string(),
                    "https://img.example/c.jpg".to_string(),
                ];
                let images = covers
                    .download_media(
                        MediaDownloadParams {
                            urls: urls.clone(),
                            max_bytes: 1024,
                            conditions: Vec::new(),
                            media: crate::RemoteMedia::Image,
                            ..MediaDownloadParams::default()
                        },
                        Box::new(DestClone(Arc::clone(&sink))),
                    )
                    .await
                    .expect("downloadMedia");
                assert_eq!(images.len(), 3);
                assert!(images[0].stored && images[2].stored);
                assert!(!images[1].stored);
                assert_eq!(images[1].error.as_deref(), Some("HTTP 404"));
                assert_eq!(images[0].content_type.as_deref(), Some("image/jpeg"));
                let store = sink.store.lock().expect("lock");
                assert_eq!(store.get("0").map(Vec::as_slice), Some(urls[0].as_bytes()));
                assert_eq!(store.get("2").map(Vec::as_slice), Some(urls[2].as_bytes()));
                assert!(!store.contains_key("1"));
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn media_downloader_client_refuses_replies_that_do_not_match_the_request() {
        /// Answers every call with one entry for an unrelated URL.
        struct Wrong;
        #[async_trait::async_trait(?Send)]
        impl MediaDownloader for Wrong {
            async fn download_media(
                &self,
                params: MediaDownloadParams,
                _sink: Box<dyn Destination>,
            ) -> Result<Vec<DownloadResult>> {
                Ok(params
                    .urls
                    .iter()
                    .take(1)
                    .map(|_| DownloadResult {
                        url: "https://elsewhere.example/x.jpg".into(),
                        ..DownloadResult::default()
                    })
                    .collect())
            }
        }
        struct Bare;
        impl MediaDownloader for Bare {}
        /// Answers the right URLs, but the first answer breaks a reply rule
        /// chosen by the URL count: stored and not modified for one URL, an
        /// over-long header for two.
        struct Contradictory;
        #[async_trait::async_trait(?Send)]
        impl MediaDownloader for Contradictory {
            async fn download_media(
                &self,
                params: MediaDownloadParams,
                _sink: Box<dyn Destination>,
            ) -> Result<Vec<DownloadResult>> {
                let bad_header = params.urls.len() == 2;
                Ok(params
                    .urls
                    .iter()
                    .map(|url| DownloadResult {
                        url: url.clone(),
                        stored: !bad_header,
                        not_modified: true,
                        age: bad_header
                            .then(|| "9".repeat(crate::MAX_DOWNLOAD_HEADER_BYTES as usize + 1)),
                        ..DownloadResult::default()
                    })
                    .collect())
            }
        }

        let client = |inner: Arc<dyn MediaDownloader>| {
            MediaDownloaderClient::new(
                capnp_rpc::new_client(MediaDownloaderServer {
                    inner,
                    window: 4096,
                }),
                4096,
            )
        };
        let sink = || -> Box<dyn Destination> {
            Box::new(MemDest {
                store: Mutex::new(HashMap::new()),
            })
        };
        let params = |n: usize| MediaDownloadParams {
            urls: (0..n)
                .map(|i| format!("https://img.example/{i}.jpg"))
                .collect(),
            max_bytes: 1024,
            conditions: Vec::new(),
            media: crate::RemoteMedia::Image,
            ..MediaDownloadParams::default()
        };

        let wrong = client(Arc::new(Wrong));
        let short = wrong
            .download_media(params(2), sink())
            .await
            .expect_err("one answer for two urls");
        assert_eq!(short.code, crate::PluginErrorCode::Internal);
        assert!(short.message.contains("1 of 2"));
        let renamed = wrong
            .download_media(params(1), sink())
            .await
            .expect_err("answer names another url");
        assert!(renamed.message.contains("different url"));
        let contradictory = client(Arc::new(Contradictory));
        let both = contradictory
            .download_media(params(1), sink())
            .await
            .expect_err("stored and not modified");
        assert!(both.message.contains("both stored and not modified"));
        let long = contradictory
            .download_media(params(2), sink())
            .await
            .expect_err("over-long header");
        assert!(long.message.contains("header value over"));

        for bad in [
            params(0),
            params(crate::MAX_DOWNLOAD_URLS as usize + 1),
            MediaDownloadParams {
                max_bytes: 0,
                ..params(1)
            },
            MediaDownloadParams {
                max_bytes: crate::MAX_IMAGE_BYTES + 1,
                ..params(1)
            },
            MediaDownloadParams {
                max_bytes: crate::MAX_AUDIO_BYTES + 1,
                media: crate::RemoteMedia::Audio,
                ..params(1)
            },
            MediaDownloadParams {
                conditions: vec![crate::DownloadCondition::default(); 2],
                ..params(1)
            },
            MediaDownloadParams {
                conditions: vec![crate::DownloadCondition {
                    if_none_match: Some("x".repeat(crate::MAX_DOWNLOAD_HEADER_BYTES as usize + 1)),
                    if_modified_since: None,
                }],
                ..params(1)
            },
            MediaDownloadParams {
                range_length: 1025,
                ..params(1)
            },
            MediaDownloadParams {
                range_start: u64::MAX,
                range_length: 1,
                ..params(1)
            },
            MediaDownloadParams {
                range_length: 1,
                conditions: vec![crate::DownloadCondition::default()],
                ..params(1)
            },
        ] {
            let err = wrong
                .download_media(bad, sink())
                .await
                .expect_err("out-of-bounds request");
            assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);
        }

        // A stored range says how long the body it came from is.
        let ranged = MediaDownloadParams {
            range_start: 90,
            range_length: 10,
            ..params(1)
        };
        let answer = |complete_length| DownloadResult {
            url: ranged.urls[0].clone(),
            stored: true,
            complete_length,
            ..DownloadResult::default()
        };
        assert!(check_download_reply(&ranged, &[answer(Some(100))]).is_ok());
        for held in [None, Some(99)] {
            let err = check_download_reply(&ranged, &[answer(held)]).expect_err("no such range");
            assert!(err.message.contains("a body that holds it"), "{err:?}");
        }

        let bare = client(Arc::new(Bare));
        assert!(bare.health().await.expect("default health").ok);
        let err = bare
            .download_media(params(1), sink())
            .await
            .expect_err("default downloadMedia");
        assert_eq!(err.code, crate::PluginErrorCode::Unsupported);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn database_migrations_roundtrip() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: None,
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let empty = client
                    .database_migrations("CACHE")
                    .await
                    .expect("databaseMigrations");
                assert!(empty.is_empty());
                let migrations = client
                    .database_migrations("DB")
                    .await
                    .expect("databaseMigrations");
                assert_eq!(migrations.len(), 1);
                assert_eq!(migrations[0].id, "create-notes");
                assert!(matches!(
                    migrations[0].operations.first(),
                    Some(PluginMigrationOp::Schema(sql)) if sql.contains("notes")
                ));
            })
            .await;
    }

    fn schema_mig(id: &str, sql: impl Into<String>) -> PluginMigration {
        PluginMigration {
            id: id.into(),
            operations: vec![PluginMigrationOp::Schema(sql.into())],
        }
    }

    fn n_migrations(n: usize) -> Vec<PluginMigration> {
        (0..n)
            .map(|i| schema_mig(&format!("m{i:03}"), "x"))
            .collect()
    }

    fn n_ops(n: usize) -> PluginMigration {
        PluginMigration {
            id: "ops".into(),
            operations: (0..n)
                .map(|_| PluginMigrationOp::Schema("x".into()))
                .collect(),
        }
    }

    fn encode_then_decode(migrations: &[PluginMigration]) -> Result<Vec<PluginMigration>> {
        require_plugin_migration_registration(migrations)?;
        let mut message = capnp::message::Builder::new_default();
        {
            let ok = message.init_root::<plugin_migrations_ok::Builder>();
            fill_plugin_migrations(ok, migrations)?;
        }
        let reader = message
            .get_root_as_reader::<plugin_migrations_ok::Reader<'_>>()
            .map_err(from_capnp)?;
        read_plugin_migrations(reader)
    }

    fn decode_unbounded(
        fill: impl FnOnce(plugin_migrations_ok::Builder<'_>),
    ) -> Result<Vec<PluginMigration>> {
        let mut message = capnp::message::Builder::new_default();
        {
            let ok = message.init_root::<plugin_migrations_ok::Builder>();
            fill(ok);
        }
        let reader = message
            .get_root_as_reader::<plugin_migrations_ok::Reader<'_>>()
            .map_err(from_capnp)?;
        read_plugin_migrations(reader)
    }

    #[test]
    fn plugin_migrations_roundtrip_at_count_limit() {
        let migrations = n_migrations(MAX_LIST_PAGE as usize);
        let back = encode_then_decode(&migrations).expect("count N");
        assert_eq!(back, migrations);
    }

    #[test]
    fn plugin_migrations_decode_count_plus_one_is_payload_too_large() {
        let n = MAX_LIST_PAGE + 1;
        let err = decode_unbounded(|mut ok| {
            let mut list = ok.reborrow().init_migrations(n);
            for i in 0..n {
                let mut m = list.reborrow().get(i);
                m.set_id(format!("m{i:03}"));
                m.reborrow().init_operations(1).get(0).set_schema("x");
            }
        })
        .expect_err("count N+1");
        assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
        assert!(err.message.contains("maxListPage"), "{err}");
    }

    #[test]
    fn plugin_migrations_roundtrip_at_ops_limit() {
        let migrations = vec![n_ops(MAX_PLUGIN_MIGRATION_OPS as usize)];
        let back = encode_then_decode(&migrations).expect("ops N");
        assert_eq!(back, migrations);
    }

    #[test]
    fn plugin_migrations_decode_ops_plus_one_is_payload_too_large() {
        let n = MAX_PLUGIN_MIGRATION_OPS + 1;
        let err = decode_unbounded(|mut ok| {
            let mut list = ok.reborrow().init_migrations(1);
            let mut m = list.reborrow().get(0);
            m.set_id("ops");
            let mut ops = m.reborrow().init_operations(n);
            for i in 0..n {
                ops.reborrow().get(i).set_schema("x");
            }
        })
        .expect_err("ops N+1");
        assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
        assert!(err.message.contains("maxPluginMigrationOps"), "{err}");
    }

    fn n_ops_spread(total: usize, per_migration: usize) -> Vec<PluginMigration> {
        assert!(per_migration > 0);
        let full = total / per_migration;
        let rem = total % per_migration;
        let mut out = Vec::new();
        for i in 0..full {
            let mut m = n_ops(per_migration);
            m.id = format!("t{i:03}");
            out.push(m);
        }
        if rem > 0 {
            let mut m = n_ops(rem);
            m.id = format!("t{full:03}");
            out.push(m);
        }
        out
    }

    #[test]
    fn plugin_migrations_roundtrip_at_total_ops_limit() {
        let per = MAX_PLUGIN_MIGRATION_OPS as usize / 2;
        let migrations = n_ops_spread(MAX_PLUGIN_MIGRATION_TOTAL_OPS as usize, per);
        let back = encode_then_decode(&migrations).expect("total ops N");
        assert_eq!(back, migrations);
    }

    #[test]
    fn plugin_migrations_decode_total_ops_plus_one_is_payload_too_large() {
        let per = MAX_PLUGIN_MIGRATION_OPS;
        let n = (MAX_PLUGIN_MIGRATION_TOTAL_OPS / per) + 1;
        let err = decode_unbounded(|mut ok| {
            let mut list = ok.reborrow().init_migrations(n);
            for i in 0..n {
                let mut m = list.reborrow().get(i);
                m.set_id(format!("m{i:03}"));
                let mut ops = m.reborrow().init_operations(per);
                for j in 0..per {
                    ops.reborrow().get(j).set_schema("x");
                }
            }
        })
        .expect_err("total ops N+1");
        assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
        assert!(err.message.contains("maxPluginMigrationTotalOps"), "{err}");
    }

    #[test]
    fn plugin_migrations_roundtrip_at_sql_limit() {
        let sql = "x".repeat(MAX_SCALAR_BYTES as usize);
        let migrations = vec![schema_mig("", sql)];
        let back = encode_then_decode(&migrations).expect("sql N");
        assert_eq!(back, migrations);
    }

    #[test]
    fn plugin_migrations_decode_sql_plus_one_is_payload_too_large() {
        let sql = "x".repeat(MAX_SCALAR_BYTES as usize + 1);
        let err = decode_unbounded(|mut ok| {
            let mut list = ok.reborrow().init_migrations(1);
            let mut m = list.reborrow().get(0);
            m.set_id("sql");
            m.reborrow().init_operations(1).get(0).set_schema(&sql);
        })
        .expect_err("sql N+1");
        assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
        assert!(err.message.contains("maxScalarBytes"), "{err}");
    }

    #[test]
    fn plugin_migrations_roundtrip_at_aggregate_limit() {
        let max_reg = MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES as usize;
        let id = "a";
        let sql = "x".repeat(max_reg - id.len());
        let migrations = vec![schema_mig(id, sql)];
        let back = encode_then_decode(&migrations).expect("aggregate N");
        assert_eq!(back, migrations);
    }

    #[test]
    fn plugin_migrations_decode_aggregate_plus_one_is_payload_too_large() {
        let half = (MAX_SCALAR_BYTES as usize) / 2 + 1;
        let sql = "x".repeat(half);
        let err = decode_unbounded(|mut ok| {
            let mut list = ok.reborrow().init_migrations(2);
            for (i, id) in ["a", "b"].iter().enumerate() {
                let mut m = list.reborrow().get(u32::try_from(i).expect("index"));
                m.set_id(id);
                m.reborrow().init_operations(1).get(0).set_schema(&sql);
            }
        })
        .expect_err("aggregate N+1");
        assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
        assert!(
            err.message.contains("maxPluginMigrationRegistrationBytes"),
            "{err}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn database_migrations_rpc_rejects_count_plus_one() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(256 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: Some(n_migrations(MAX_LIST_PAGE as usize + 1)),
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let err = client
                    .database_migrations("DB")
                    .await
                    .expect_err("oversize registration");
                assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn database_migrations_rpc_roundtrip_at_count_limit() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(256 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let registered = n_migrations(MAX_LIST_PAGE as usize);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: Some(registered.clone()),
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let back = client
                    .database_migrations("DB")
                    .await
                    .expect("count N roundtrip");
                assert_eq!(back, registered);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn database_migrations_rpc_rejects_total_ops_plus_one() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(256 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let per = MAX_PLUGIN_MIGRATION_OPS as usize / 2;
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: Some(n_ops_spread(
                        MAX_PLUGIN_MIGRATION_TOTAL_OPS as usize + 1,
                        per,
                    )),
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let err = client
                    .database_migrations("DB")
                    .await
                    .expect_err("oversize total ops");
                assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
                assert!(err.message.contains("maxPluginMigrationTotalOps"), "{err}");
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn open_forwards_binding_values() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(CaptureDbPlugin {
                    seen: Mutex::new(None),
                });
                let seen = Arc::clone(&plugin);
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let sent = BindingValues {
                    config: ExtensibleConfig {
                        schema_version: 1,
                        media_type: "application/vnd.bookclerk.db-connect+json".into(),
                        payload: br#"{"backend":"postgres","url":"postgres://example/db"}"#
                            .to_vec(),
                    },
                    secrets: ExtensibleConfig {
                        schema_version: 1,
                        media_type: "application/json".into(),
                        payload: br#"{"token":"s"}"#.to_vec(),
                    },
                    adapter: crate::DatabaseAdapterConfig {
                        plugin_data_dir: "/tmp/plugins/probe/data".into(),
                        binding: Some("DB".into()),
                        ..crate::DatabaseAdapterConfig::default()
                    },
                    network: crate::NetworkGrant {
                        outbound: true,
                        domains: vec!["api.example.com".into(), "abs.home.lan:13378".into()],
                        tcp: vec!["[fd00::5]:5432".into()],
                        settings: vec![
                            crate::SettingNetworkGrant {
                                key: "server_url".into(),
                                network: crate::SettingNetwork::Fetch,
                                destination: "http://abs.home.lan:13378".into(),
                                state: crate::SettingGrantState::Approved,
                                error: String::new(),
                            },
                            crate::SettingNetworkGrant {
                                key: "db".into(),
                                network: crate::SettingNetwork::Tcp,
                                destination: String::new(),
                                state: crate::SettingGrantState::Invalid,
                                error: "the value names no valid port".into(),
                            },
                        ],
                    },
                    host_env: [("AWS_PROFILE".to_string(), "prod".to_string())]
                        .into_iter()
                        .collect(),
                    host_files: [(
                        "~/.aws/credentials".to_string(),
                        "[prod]\naws_access_key_id = AKIA\n".to_string(),
                    )]
                    .into_iter()
                    .collect(),
                    scopes: vec![
                        "activity.progress:read".into(),
                        "plugins.demo_pinged:write".into(),
                    ],
                    purpose: crate::InvocationPurpose::Serve,
                };
                let err = match client
                    .open(
                        &Invocation::default(),
                        HostBindings::from_values(sent.clone()),
                    )
                    .await
                {
                    Err(err) => err,
                    Ok(_) => panic!("probe guest must return unsupported, not entrypoints"),
                };
                assert_eq!(err.code, PluginErrorCode::Unsupported);
                let got = seen
                    .seen
                    .lock()
                    .expect("seen")
                    .clone()
                    .expect("guest received bindings");
                assert_eq!(got, sent);
            })
            .await;
    }

    /// Guest that re-exports its granted `WORK_FS` storage binding as its own
    /// `storage` entrypoint, so host calls round-trip through the guest vat.
    struct StorageEchoPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for StorageEchoPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            Ok(PluginDescribe {
                api_version: PRODUCT_API_VERSION,
                id: "storage_echo".into(),
                capabilities: PluginCapabilities {
                    entrypoints: vec![Entrypoint::Storage],
                    ..PluginCapabilities::default()
                },
                rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
                scalar_limits: ScalarLimits::default().into(),
                ..PluginDescribe::default()
            })
        }

        async fn open(&self, _invocation: Invocation, bindings: Bindings) -> Result<Entrypoints> {
            let storage = bindings
                .storage
                .ok_or_else(|| PluginError::invalid_params("WORK_FS binding missing"))?;
            Ok(Entrypoints {
                storage: Some(storage),
                ..Entrypoints::default()
            })
        }
    }

    /// Host dataset that records the points written to it.
    #[derive(Default)]
    struct RecordingDataset {
        /// Every point written, in order.
        points: Mutex<Vec<crate::DataPoint>>,
    }

    #[async_trait::async_trait(?Send)]
    impl crate::MetricsDataset for RecordingDataset {
        async fn write_data_points(
            &self,
            points: Vec<crate::DataPoint>,
        ) -> Result<crate::DataPointsWritten> {
            let accepted = u32::try_from(points.len()).unwrap_or(u32::MAX);
            self.points.lock().expect("lock").extend(points);
            Ok(crate::DataPointsWritten { accepted })
        }
    }

    /// Guest that writes through its `DOWNLOADS` dataset when opened: one
    /// good point, then one past the blob limit (which must not arrive).
    struct DatasetWriterPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for DatasetWriterPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            StorageEchoPlugin.describe().await
        }

        async fn open(
            &self,
            _invocation: Invocation,
            mut bindings: Bindings,
        ) -> Result<Entrypoints> {
            let dataset = bindings
                .take_named_metrics_dataset("DOWNLOADS")
                .ok_or_else(|| PluginError::invalid_params("DOWNLOADS binding missing"))?;
            let written = dataset
                .dataset
                .write_data_points(vec![crate::DataPoint {
                    blobs: vec![
                        crate::DataPointValue::Text("audible".into()),
                        crate::DataPointValue::Null,
                        crate::DataPointValue::Bytes(vec![1, 2]),
                    ],
                    doubles: vec![1024.5, -3.0],
                    indexes: vec![crate::DataPointValue::Text("acct".into())],
                }])
                .await?;
            assert_eq!(written.accepted, 1);
            let refused = dataset
                .dataset
                .write_data_points(vec![crate::DataPoint {
                    blobs: vec![crate::DataPointValue::Null; 21],
                    ..crate::DataPoint::default()
                }])
                .await
                .expect_err("21 blobs are refused");
            assert_eq!(refused.code, PluginErrorCode::InvalidParams);
            Ok(Entrypoints::default())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn open_forwards_metrics_dataset_bindings() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                tokio::task::spawn_local(async move {
                    let _ =
                        serve_plugin(Arc::new(DatasetWriterPlugin), server_r, server_w, 64 * 1024)
                            .await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let dataset = Arc::new(RecordingDataset::default());
                client
                    .open(
                        &Invocation::default(),
                        HostBindings {
                            metrics_datasets: vec![(
                                "DOWNLOADS".to_string(),
                                Arc::clone(&dataset) as Arc<dyn crate::MetricsDataset>,
                            )],
                            ..HostBindings::default()
                        },
                    )
                    .await
                    .expect("open with DOWNLOADS");
                let points = dataset.points.lock().expect("lock").clone();
                assert_eq!(points.len(), 1);
                assert_eq!(points[0].doubles, vec![1024.5, -3.0]);
                assert_eq!(points[0].blobs[2], crate::DataPointValue::Bytes(vec![1, 2]));
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_dataset_server_refuses_what_the_client_would_not_send() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let dataset = Arc::new(RecordingDataset::default());
                let client: crate::plugin_capnp::metrics_dataset::Client =
                    capnp_rpc::new_client(metrics_datasets_glue::MetricsDatasetServer {
                        inner: Arc::clone(&dataset) as Arc<dyn crate::MetricsDataset>,
                    });
                // A raw request past the per-call cap, refused by count.
                let mut req = client.write_data_points_request();
                req.get().init_points(251);
                let reply = req.send().promise.await.expect("reply");
                let result = crate::generated::read_write_data_points_reply(
                    reply.get().expect("reply").get_result().expect("result"),
                )
                .expect("decode");
                let err = result.expect_err("251 points are refused");
                assert_eq!(err.code, PluginErrorCode::LimitExceeded);
                // A raw point past the blob limit, refused after decoding.
                let mut req = client.write_data_points_request();
                {
                    let list = req.get().init_points(1);
                    list.get(0).init_blobs(21);
                }
                let reply = req.send().promise.await.expect("reply");
                let result = crate::generated::read_write_data_points_reply(
                    reply.get().expect("reply").get_result().expect("result"),
                )
                .expect("decode");
                let err = result.expect_err("21 blobs are refused");
                assert_eq!(err.code, PluginErrorCode::InvalidParams);
                assert!(dataset.points.lock().expect("lock").is_empty());
            })
            .await;
    }

    /// Guest that re-exports its `FILES` bucket binding as its own `storage`
    /// entrypoint, so host calls round-trip through `Bindings.buckets`.
    struct BucketEchoPlugin;

    #[async_trait::async_trait(?Send)]
    impl PluginWorker for BucketEchoPlugin {
        async fn describe(&self) -> Result<PluginDescribe> {
            StorageEchoPlugin.describe().await
        }

        async fn open(
            &self,
            _invocation: Invocation,
            mut bindings: Bindings,
        ) -> Result<Entrypoints> {
            let bucket = bindings
                .take_named_bucket("FILES")
                .ok_or_else(|| PluginError::invalid_params("FILES binding missing"))?;
            Ok(Entrypoints {
                storage: Some(bucket.bucket),
                ..Entrypoints::default()
            })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn open_forwards_bucket_bindings() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(Arc::new(BucketEchoPlugin), server_r, server_w, 64 * 1024)
                        .await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let store = Arc::new(MemDest {
                    store: Mutex::new(HashMap::new()),
                });
                let opened = client
                    .open(
                        &Invocation::default(),
                        HostBindings {
                            buckets: vec![(
                                "FILES".to_string(),
                                Arc::clone(&store) as Arc<dyn Destination>,
                            )],
                            ..HostBindings::default()
                        },
                    )
                    .await
                    .expect("open with FILES");
                let bucket = opened.storage.expect("guest exports the bucket");
                bucket
                    .put(
                        "logs/a.parquet",
                        Box::pin(std::io::Cursor::new(b"rows".to_vec())),
                        WriteOptions::default(),
                    )
                    .await
                    .expect("put through the bucket");
                assert_eq!(
                    store
                        .store
                        .lock()
                        .expect("lock")
                        .get("logs/a.parquet")
                        .map(Vec::as_slice),
                    Some(&b"rows"[..]),
                );
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn open_forwards_storage_binding() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                tokio::task::spawn_local(async move {
                    let _ =
                        serve_plugin(Arc::new(StorageEchoPlugin), server_r, server_w, 64 * 1024)
                            .await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);

                let missing = client
                    .open(&Invocation::default(), HostBindings::default())
                    .await
                    .err()
                    .expect("no storage binding -> guest refuses open");
                assert_eq!(missing.code, PluginErrorCode::InvalidParams);

                let store = Arc::new(MemDest {
                    store: Mutex::new(HashMap::new()),
                });
                let opened = client
                    .open(
                        &Invocation::default(),
                        HostBindings {
                            storage: Some(Arc::clone(&store) as Arc<dyn Destination>),
                            ..HostBindings::default()
                        },
                    )
                    .await
                    .expect("open with WORK_FS");
                let storage = opened.storage.expect("guest exports storage");
                storage
                    .put(
                        "work/notes.txt",
                        Box::pin(std::io::Cursor::new(b"granted".to_vec())),
                        WriteOptions::default(),
                    )
                    .await
                    .expect("put through guest");
                assert_eq!(
                    store
                        .store
                        .lock()
                        .expect("lock")
                        .get("work/notes.txt")
                        .map(Vec::as_slice),
                    Some(&b"granted"[..]),
                    "bytes land in the host-granted store"
                );
                let head = storage
                    .head("work/notes.txt")
                    .await
                    .expect("head through guest")
                    .expect("present");
                assert_eq!(head.size, 7);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn open_injects_named_database_binding() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let store = Arc::new(MemDest {
                    store: Mutex::new(HashMap::new()),
                });
                let plugin = Arc::new(DbProbePlugin {
                    dest: Arc::clone(&store),
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let opened = client
                    .open(
                        &Invocation {
                            id: "probe".into(),
                            ..Invocation::default()
                        },
                        HostBindings {
                            values: BindingValues::default(),
                            events: None,
                            databases: vec![(
                                "DB".to_string(),
                                Arc::new(GuestDbProbe) as Arc<dyn GuestDatabase>,
                            )],
                            cancel: Arc::new(TestCancel(Arc::new(AtomicBool::new(false)))),
                            storage: None,
                            queues: Vec::new(),
                            kv: Vec::new(),
                            buckets: Vec::new(),
                            metrics_datasets: Vec::new(),
                            sockets: None,
                            webhooks: None,
                            notify: None,
                            origin: None,
                            ai: None,
                            activity: None,
                            patrons: None,
                            library: None,
                            discover: None,
                        },
                    )
                    .await
                    .expect("open");
                let runner = opened.job_runner.expect("jobRunner");
                let granted = Arc::new(DestClone(Arc::clone(&store)));
                let outcome = runner
                    .job(
                        &JobInvocation::stream_copy("probe", "{}"),
                        granted.clone() as Arc<dyn Source>,
                        granted as Arc<dyn Destination>,
                        Arc::new(NoopProgress),
                        Arc::new(TestCancel(Arc::new(AtomicBool::new(false)))),
                    )
                    .await
                    .expect("job");
                match outcome {
                    JobOutcome::Completed { message, .. } => {
                        assert_eq!(message, "named-database-injected");
                    }
                    other => panic!("expected completed, got {other:?}"),
                }
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn typed_error_preserves_internal_when_message_says_not_found() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: None,
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let dest = open_default(&client).await.storage.expect("storage");
                let err = dest.head("internal-msg").await.expect_err("must fail");
                assert_eq!(err.code, PluginErrorCode::Internal);
                assert!(err.message.contains("not_found"));
                let unknown = dest.head("unknown-code").await.expect_err("unknown");
                assert_eq!(unknown.code, PluginErrorCode::Unknown);
                assert_eq!(unknown.wire_str(), "future_retry_policy");
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn list_page_overflow_is_payload_too_large() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(256 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: None,
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let dest = open_default(&client).await.storage.expect("storage");
                let err = dest
                    .list(ListOptions::default())
                    .await
                    .expect_err("oversize page");
                assert_eq!(err.code, PluginErrorCode::PayloadTooLarge);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn mid_stream_source_failure_is_not_eof() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let plugin = Arc::new(TestPlugin {
                    dest: Arc::new(MemDest {
                        store: Mutex::new(HashMap::new()),
                    }),
                    migrations: None,
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let dest = open_default(&client).await.storage.expect("storage");
                dest.put(
                    "keep",
                    Box::pin(std::io::Cursor::new(b"original".to_vec())),
                    WriteOptions::default(),
                )
                .await
                .expect("seed");
                dest.put(
                    "keep",
                    Box::pin(FailAfter { remain: 8 }),
                    WriteOptions {
                        content_length: Some(100),
                        ..Default::default()
                    },
                )
                .await
                .expect_err("failing put must not publish");
                let got = dest.get("fail-mid", None).await.expect("open fail-mid");
                let mut body = got.body;
                let mut buf = Vec::new();
                let err = body.read_to_end(&mut buf).await.expect_err("must not eof");
                assert_ne!(err.kind(), std::io::ErrorKind::UnexpectedEof);
                let keep = dest.get("keep", None).await.expect("keep");
                let mut out = Vec::new();
                let mut body = keep.body;
                body.read_to_end(&mut out).await.unwrap();
                assert_eq!(out, b"original");
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn lease_loss_stops_attempt_a_before_commit() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (client_end, server_end) = duplex(64 * 1024);
                let (server_r, server_w) = tokio::io::split(server_end);
                let (client_r, client_w) = tokio::io::split(client_end);
                let store = Arc::new(MemDest {
                    store: Mutex::new(HashMap::new()),
                });
                let plugin = Arc::new(LeasePlugin {
                    dest: Arc::clone(&store),
                });
                tokio::task::spawn_local(async move {
                    let _ = serve_plugin(plugin, server_r, server_w, 64 * 1024).await;
                });
                let (client, rpc) = connect_plugin(client_r, client_w, 64 * 1024);
                tokio::task::spawn_local(rpc);
                let runner = open_default(&client).await.job_runner.expect("jobRunner");
                let granted = Arc::new(DestClone(Arc::clone(&store)));
                let flag = Arc::new(AtomicBool::new(false));
                let cancel_flag = Arc::clone(&flag);
                tokio::task::spawn_local(async move {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    cancel_flag.store(true, Ordering::SeqCst);
                });
                let outcome = tokio::time::timeout(
                    Duration::from_secs(10),
                    runner.job(
                        &JobInvocation::stream_copy("lease", "{}"),
                        granted.clone() as Arc<dyn Source>,
                        granted as Arc<dyn Destination>,
                        Arc::new(NoopProgress),
                        Arc::new(TestCancel(flag)),
                    ),
                )
                .await
                .expect("lease-loss timed out")
                .expect("handle");
                match outcome {
                    JobOutcome::Cancelled { message } => {
                        assert!(message.contains("fence"), "{message}");
                    }
                    other => panic!("expected cancelled, got {other:?}"),
                }
                assert!(
                    store.store.lock().expect("lock").get("from-a").is_none(),
                    "attempt A must not commit after fence loss"
                );
            })
            .await;
    }
}

#[cfg(test)]
mod error_details_tests {
    #![allow(clippy::missing_panics_doc)]

    use super::{read_error, read_error_details, write_error};
    use crate::plugin_capnp::plugin_error;
    use crate::{LimitExceeded, PluginError, PluginErrorCode};

    #[test]
    fn details_round_trip_through_the_wire_struct() {
        let limit = LimitExceeded::new("maxRequestBytes", 4096, 5000);
        let err = PluginError::limit_exceeded(limit.clone());
        let mut message = capnp::message::Builder::new_default();
        write_error(message.init_root::<plugin_error::Builder<'_>>(), &err);
        let reader = message
            .get_root_as_reader::<plugin_error::Reader<'_>>()
            .expect("root");
        assert_eq!(
            reader
                .get_details()
                .expect("details")
                .to_str()
                .expect("utf8"),
            r#"{"cap":4096,"limit":"maxRequestBytes","used":5000}"#
        );
        let back = read_error(reader);
        assert_eq!(back.code, PluginErrorCode::LimitExceeded);
        assert_eq!(back.message, err.message);
        assert_eq!(back.details, err.details);
        assert_eq!(back.limit(), Some(limit));

        let plain = PluginError::not_found("nothing here");
        let mut message = capnp::message::Builder::new_default();
        write_error(message.init_root::<plugin_error::Builder<'_>>(), &plain);
        let reader = message
            .get_root_as_reader::<plugin_error::Reader<'_>>()
            .expect("root");
        assert_eq!(reader.get_details().expect("details").len(), 0);
        assert_eq!(read_error(reader).details, None);
    }

    #[test]
    fn malformed_details_are_dropped_not_fatal() {
        assert_eq!(read_error_details(""), None);
        assert_eq!(read_error_details("[1,2]"), None);
        assert_eq!(read_error_details("not json"), None);
        assert_eq!(read_error_details("42"), None);
        let too_long = format!(
            "{{\"k\":\"{}\"}}",
            "x".repeat(crate::MAX_SCALAR_BYTES as usize)
        );
        assert_eq!(read_error_details(&too_long), None);
        let map = read_error_details(r#"{"engineCode":"23505"}"#).expect("object");
        assert_eq!(map["engineCode"], "23505");
    }
}
