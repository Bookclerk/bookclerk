//! Grant algebra for owner plugins on a branch node (H-4 design, section 5;
//! step 8).
//!
//! A library deploys a plugin to a host with the grant the
//! library's operator approved (the *request*). The host's own operator
//! approves it before anything runs and may narrow it; the stored approval
//! is the request as reviewed plus the *consent* (`library
//! control_plane::remote_consents`). This module decides:
//!
//! - [`remote_request_within`]: whether a request stays inside what was
//!   reviewed. A new version that asks for anything more (a domain, a
//!   binding, network at all, a larger budget) needs approval again.
//! - [`remote_consent`]: the consent an operator gives, the request minus
//!   what they deny. Nothing outside the request can be added, so a host
//!   can narrow but never widen.
//! - [`narrow_remote_grant`]: the grant the guest runs with, the current
//!   request intersected with the consent. Denied network destinations are
//!   recorded as operator denials, so the spawn path's re-evaluation of
//!   the manifest never brings them back.
//! - [`remote_platform_auto_approval`]: a Bookclerk platform plugin is
//!   approved without asking only when this host's own provenance check
//!   says the owner's artifact is the bundled one, the request stays
//!   inside the platform envelope, and it asks for no larger budget than
//!   this host gives its own install of the plugin.
//!
//! Every comparison is strict: an unparsable grant, an unknown network
//! mode, or a missing field reads as wider, never narrower.

use std::collections::{BTreeMap, BTreeSet};

use crate::consent::{
    effective_cpu_rate_percent, effective_disk_mib, effective_extra_processes,
    effective_memory_mib, PluginGrant,
};
use crate::Result;
use bookclerk_plugin_manifest::Scope;

/// What a host operator takes out of an owner plugin's request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteNarrowing {
    /// Outbound domain patterns to deny.
    pub deny_domains: BTreeSet<String>,
    /// Host bindings to deny (`secrets`, `oauth`, `kv`, ...).
    pub deny_bindings: BTreeSet<String>,
    /// Requested own-agent hosts to refuse: requests to them carry
    /// Bookclerk's agent. The hosts stay reachable.
    pub deny_own_user_agent_hosts: BTreeSet<String>,
    /// Requested consent scopes to refuse. A scope the plugin needs cannot
    /// be refused; leave the plugin unapproved instead.
    pub deny_scopes: BTreeSet<Scope>,
    /// Turn outbound network off altogether.
    pub deny_network: bool,
}

/// True when `mode` is outbound (anything else is read as deny).
fn outbound(mode: &str) -> bool {
    mode.eq_ignore_ascii_case("outbound")
}

/// A workerd isolate limit (`cpu_ms`, `subrequests`) as compared here.
///
/// Unset leaves the limit to the version's manifest, which may ask for up
/// to the hard cap, so it reads as the largest value; `0` resolves to the
/// default as the manifest's limits do; any other value reads as itself
/// (never lowered by the cap, so a value above it still reads as wider).
fn workerd_limit(value: Option<u32>, default: u32) -> u32 {
    match value {
        None => u32::MAX,
        Some(0) => default,
        Some(value) => value,
    }
}

/// True when `wider` asks for a larger budget than `ceiling`, comparing
/// the effective values: an unset jail budget is its host default (an
/// unset `cpu_rate_percent` is the default rate, not "less than any"), and
/// an unset workerd limit reads as the largest ([`workerd_limit`]).
fn budget_wider(ceiling: &PluginGrant, wider: &PluginGrant) -> bool {
    use bookclerk_plugin_manifest::WorkerdLimits;
    effective_memory_mib(wider.memory_mib) > effective_memory_mib(ceiling.memory_mib)
        || effective_disk_mib(wider.disk_mib) > effective_disk_mib(ceiling.disk_mib)
        || effective_cpu_rate_percent(wider.cpu_rate_percent)
            > effective_cpu_rate_percent(ceiling.cpu_rate_percent)
        || effective_extra_processes(wider.extra_processes)
            > effective_extra_processes(ceiling.extra_processes)
        || workerd_limit(wider.cpu_ms, WorkerdLimits::DEFAULT_CPU_MS)
            > workerd_limit(ceiling.cpu_ms, WorkerdLimits::DEFAULT_CPU_MS)
        || workerd_limit(wider.subrequests, WorkerdLimits::DEFAULT_SUBREQUESTS)
            > workerd_limit(ceiling.subrequests, WorkerdLimits::DEFAULT_SUBREQUESTS)
}

/// True when `requested` asks for nothing outside `reviewed`: the same
/// plugin, every capability set a subset, network no wider (outbound only
/// if reviewed outbound), undeclared redirects only if reviewed, and no
/// larger budget.
#[must_use]
pub fn remote_request_within(reviewed: &PluginGrant, requested: &PluginGrant) -> bool {
    reviewed.plugin_key == requested.plugin_key
        && (!outbound(&requested.network_mode) || outbound(&reviewed.network_mode))
        && requested.domains.is_subset(&reviewed.domains)
        && requested.tcp.is_subset(&reviewed.tcp)
        && requested.address_cidrs.is_subset(&reviewed.address_cidrs)
        && (!requested.allow_undeclared_public_redirects
            || reviewed.allow_undeclared_public_redirects)
        // A consent reviewed before the permission existed keeps what the
        // manifest declares, as a local legacy grant does; a host the
        // operator refused was answered.
        && reviewed.own_user_agent_hosts.as_ref().is_none_or(|approved| {
            requested
                .approved_own_user_agent_hosts()
                .iter()
                .all(|host| approved.contains(host) || reviewed.own_user_agent_refused_hosts.contains(host))
        })
        && requested.bindings.is_subset(&reviewed.bindings)
        && requested
            .compatibility_flags
            .is_subset(&reviewed.compatibility_flags)
        && requested.entrypoints.is_subset(&reviewed.entrypoints)
        && requested
            .scopes
            .iter()
            .all(|scope| crate::consent::scope_granted(&reviewed.scopes, scope))
        && requested.jobs.is_subset(&reviewed.jobs)
        && !budget_wider(reviewed, requested)
}

/// Operator-facing lines naming what `requested` asks for beyond `reviewed`.
///
/// The same lines (and header) the local consent flow prints for a widened
/// plugin ([`crate::PendingStructural::summary_lines`]), plus network turned
/// on and larger budgets, which only an owner request can change. Network
/// destinations are compared exactly as [`remote_request_within`] compares
/// them (whole TCP grants, exact patterns and ranges), so the lines are
/// empty exactly when that holds.
///
/// # Arguments
///
/// * `reviewed` - The owner's request as this host's operator approved it.
/// * `requested` - The owner's current request.
///
/// # Returns
///
/// A header line then one indented line per kind of widening, or nothing.
#[must_use]
pub fn remote_request_changes(reviewed: &PluginGrant, requested: &PluginGrant) -> Vec<String> {
    // The reviewed request's denials are the owner's narrowing, not answers
    // this host gave, so only its effective sets count as reviewed.
    let mut baseline = reviewed.clone();
    baseline.operator_denied_domains.clear();
    baseline.operator_denied_tcp.clear();
    baseline.operator_denied_cidrs.clear();
    baseline.operator_allow_undeclared_public_redirects = None;
    baseline.refused_scopes.clear();
    let mut pending = crate::consent::pending_structural(&baseline, requested);
    // The gate compares destinations exactly; so does its diff, or a
    // regrouped TCP grant would need reapproval with nothing listed.
    pending.domains = requested
        .domains
        .difference(&reviewed.domains)
        .cloned()
        .collect();
    pending.tcp = requested.tcp.difference(&reviewed.tcp).cloned().collect();
    pending.address_cidrs = requested
        .address_cidrs
        .difference(&reviewed.address_cidrs)
        .cloned()
        .collect();
    let mut lines = pending.summary_lines();
    let mut extra = Vec::new();
    if outbound(&requested.network_mode) && !outbound(&reviewed.network_mode) {
        extra.push("  network: outbound (reviewed with network denied)".to_string());
    }
    if budget_wider(reviewed, requested) {
        extra.push("  resource budgets: larger than reviewed".to_string());
    }
    if !extra.is_empty() {
        if lines.is_empty() {
            lines.push(crate::consent::PENDING_HEADER.to_string());
        }
        lines.extend(extra);
    }
    lines
}

/// [`remote_request_changes`] for a stored consent row: what the owner's
/// current request asks for beyond the request the operator approved.
///
/// Empty when nothing was approved yet (the whole request is new), when
/// the request stays within the approval and runs with what it left, or when either grant does not
/// parse (the row's state already says `invalid_grant`).
#[must_use]
pub fn remote_row_changes(row: &bookclerk_control_plane::RemotePluginConsent) -> Vec<String> {
    let Some(reviewed) = row.approved_request_json.as_deref() else {
        return Vec::new();
    };
    match (
        serde_json::from_str::<PluginGrant>(reviewed),
        serde_json::from_str::<PluginGrant>(&row.requested_grant_json),
    ) {
        (Ok(reviewed), Ok(requested)) => {
            let mut lines = remote_request_changes(&reviewed, &requested);
            let needed = row
                .grant_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<PluginGrant>(json).ok())
                .map(|consent| refused_but_required(&reviewed, &consent, &requested))
                .unwrap_or_default();
            if !needed.is_empty() {
                if lines.is_empty() {
                    lines.push(crate::consent::PENDING_HEADER.to_string());
                }
                lines.push(format!(
                    "  now required, denied earlier: {}",
                    crate::consent::scope_list(&needed)
                ));
            }
            lines
        }
        _ => Vec::new(),
    }
}

/// The scopes this host denied that the plugin now cannot run without. The
/// request asks for nothing new, but the earlier answer no longer lets the
/// plugin run, so the operator is asked again.
fn refused_but_required(
    reviewed: &PluginGrant,
    consent: &PluginGrant,
    requested: &PluginGrant,
) -> BTreeSet<Scope> {
    crate::consent::missing_required_scopes(&consent.scopes, requested)
        .into_iter()
        .filter(|scope| crate::consent::scope_granted(&reviewed.scopes, scope))
        .collect()
}

/// The consent an operator gives to `requested` with `narrowing` applied.
///
/// # Errors
///
/// Returns an error when the narrowing names a domain, binding or own-agent
/// host the request does not ask for (it would deny nothing, and a typo must not
/// read as a narrowing that did not happen).
pub fn remote_consent(requested: &PluginGrant, narrowing: &RemoteNarrowing) -> Result<PluginGrant> {
    let unknown_domains: Vec<_> = narrowing
        .deny_domains
        .difference(&requested.domains)
        .cloned()
        .collect();
    if !unknown_domains.is_empty() {
        return Err(crate::PluginError::message(format!(
            "the request does not ask for {}",
            unknown_domains.join(", ")
        )));
    }
    let unknown_bindings: Vec<_> = narrowing
        .deny_bindings
        .difference(&requested.bindings)
        .cloned()
        .collect();
    if !unknown_bindings.is_empty() {
        return Err(crate::PluginError::message(format!(
            "the request does not ask for the binding(s) {}",
            unknown_bindings.join(", ")
        )));
    }
    let requested_own = requested.approved_own_user_agent_hosts();
    let unknown_own: Vec<_> = narrowing
        .deny_own_user_agent_hosts
        .difference(&requested_own)
        .cloned()
        .collect();
    if !unknown_own.is_empty() {
        return Err(crate::PluginError::message(format!(
            "the request does not ask to keep its own User-Agent for {}",
            unknown_own.join(", ")
        )));
    }
    let mut consent =
        crate::consent::refuse_scopes(requested.clone(), requested, &narrowing.deny_scopes)?;
    // An owner grant from before the permission (`None`) asks for nothing
    // the operator could refuse, so it stays legacy and spawn resolves it
    // against the manifest.
    consent.own_user_agent_hosts = requested.own_user_agent_hosts.as_ref().map(|_| {
        requested_own
            .difference(&narrowing.deny_own_user_agent_hosts)
            .cloned()
            .collect()
    });
    consent.own_user_agent_refused_hosts = narrowing.deny_own_user_agent_hosts.clone();
    // With network access off no request leaves, so an overlap has no
    // effect to protect and the network refusal wins.
    if let (false, Some(own)) = (narrowing.deny_network, &consent.own_user_agent_hosts) {
        if let Some((refused, approved)) =
            crate::consent::own_user_agent_conflict(own, &consent.own_user_agent_refused_hosts)
        {
            return Err(crate::consent::own_user_agent_conflict_error(
                &refused, &approved,
            ));
        }
    }
    for domain in &narrowing.deny_domains {
        consent.domains.remove(domain);
    }
    for binding in &narrowing.deny_bindings {
        consent.bindings.remove(binding);
    }
    if narrowing.deny_network {
        consent.network_mode = "deny".into();
        consent.domains.clear();
        consent.tcp.clear();
        consent.address_cidrs.clear();
        consent.allow_undeclared_public_redirects = false;
        consent.own_user_agent_hosts = Some(BTreeSet::new());
    }
    consent.approved_at = chrono::Utc::now().to_rfc3339();
    Ok(consent)
}

/// `a ∩ b` of two capability sets.
fn both<T: Clone + Ord>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> BTreeSet<T> {
    a.intersection(b).cloned().collect()
}

/// The smaller of two optional budgets, each defaulted by `effective`.
fn min_budget(a: Option<u32>, b: Option<u32>, effective: fn(Option<u32>) -> u32) -> Option<u32> {
    match (a, b) {
        (None, None) => None,
        _ => Some(effective(a).min(effective(b))),
    }
}

/// The smaller of two optional workerd limits, each resolved by
/// [`workerd_limit`] (kept unset only when both are).
fn min_workerd_limit(a: Option<u32>, b: Option<u32>, default: u32) -> Option<u32> {
    match (a, b) {
        (None, None) => None,
        _ => Some(workerd_limit(a, default).min(workerd_limit(b, default))),
    }
}

/// The grant a guest runs with: `requested ∩ consent`.
///
/// Every structural set and network destination is intersected; network
/// is outbound only when both are; undeclared redirects only when both
/// allow; budgets take the smaller. Destinations the request asks for but
/// the result lacks are recorded as operator denials, so the spawn path's
/// manifest re-evaluation ([`crate::effective_grant`]) keeps them out.
#[must_use]
pub fn narrow_remote_grant(requested: &PluginGrant, consent: &PluginGrant) -> PluginGrant {
    let network_mode = if outbound(&requested.network_mode) && outbound(&consent.network_mode) {
        "outbound".to_string()
    } else {
        "deny".to_string()
    };
    let deny = network_mode == "deny";
    let domains = if deny {
        BTreeSet::new()
    } else {
        both(&requested.domains, &consent.domains)
    };
    let tcp = if deny {
        BTreeSet::new()
    } else {
        both(&requested.tcp, &consent.tcp)
    };
    let address_cidrs = if deny {
        BTreeSet::new()
    } else {
        both(&requested.address_cidrs, &consent.address_cidrs)
    };
    let manifest_domains = if requested.manifest_domains.is_empty() {
        requested.domains.clone()
    } else {
        requested.manifest_domains.clone()
    };
    let denied_domains: BTreeSet<String> = manifest_domains
        .union(&requested.domains)
        .chain(requested.operator_denied_domains.iter())
        .filter(|domain| !domains.contains(*domain))
        .cloned()
        .collect();
    let denied_tcp = requested
        .manifest_tcp
        .union(&requested.tcp)
        .chain(requested.operator_denied_tcp.iter())
        .filter(|grant| !tcp.contains(*grant))
        .cloned()
        .collect();
    let denied_cidrs = requested
        .manifest_cidrs
        .union(&requested.address_cidrs)
        .chain(requested.operator_denied_cidrs.iter())
        .filter(|cidr| !address_cidrs.contains(*cidr))
        .cloned()
        .collect();
    let redirects = !deny
        && requested.allow_undeclared_public_redirects
        && consent.allow_undeclared_public_redirects;
    PluginGrant {
        schema_version: requested.schema_version,
        plugin_key: requested.plugin_key.clone(),
        plugin_id: requested.plugin_id.clone(),
        entrypoints: both(&requested.entrypoints, &consent.entrypoints),
        scopes: crate::consent::intersect_scopes(&consent.scopes, &requested.scopes),
        refused_scopes: consent.refused_scopes.clone(),
        scope_requests: requested.scope_requests.clone(),
        jobs: both(&requested.jobs, &consent.jobs),
        network_mode,
        operator_added_domains: both(&requested.operator_added_domains, &domains),
        operator_denied_domains: denied_domains,
        domains,
        manifest_domains,
        operator_added_tcp: both(&requested.operator_added_tcp, &tcp),
        operator_denied_tcp: denied_tcp,
        tcp,
        manifest_tcp: requested.manifest_tcp.clone(),
        operator_added_cidrs: both(&requested.operator_added_cidrs, &address_cidrs),
        operator_denied_cidrs: denied_cidrs,
        address_cidrs,
        manifest_cidrs: requested.manifest_cidrs.clone(),
        allow_undeclared_public_redirects: redirects,
        operator_allow_undeclared_public_redirects: Some(redirects),
        // The stored grant is what spawn reads back, so it holds the
        // reviewed approval narrowed to the owner's current request (a
        // consent reviewed before the permission existed approves every
        // requested host). A host the owner withdraws is gone even while
        // the manifest still declares it.
        // An owner grant from before the permission (`None`) stays legacy,
        // so spawn keeps what the manifest declares, as it does locally.
        own_user_agent_hosts: if deny {
            Some(BTreeSet::new())
        } else {
            requested.own_user_agent_hosts.as_ref().map(|asked| {
                match &consent.own_user_agent_hosts {
                    Some(approved) => both(approved, asked),
                    None => asked.clone(),
                }
            })
        },
        own_user_agent_reason: requested.own_user_agent_reason.clone(),
        host_env_reason: requested.host_env_reason.clone(),
        host_files_reason: requested.host_files_reason.clone(),
        media_hosts_reason: requested.media_hosts_reason.clone(),
        gpu_reason: requested.gpu_reason.clone(),
        metrics_blobs: requested.metrics_blobs.clone(),
        // Targets name folders on the owner's computer, not this one: here
        // each path is read where the manifest says.
        host_file_targets: BTreeMap::new(),
        bucket_targets: BTreeMap::new(),
        own_user_agent_refused_hosts: consent.own_user_agent_refused_hosts.clone(),
        declared_own_user_agent_hosts: requested.own_user_agent_hosts.clone(),
        bindings: both(&requested.bindings, &consent.bindings),
        compatibility_flags: both(&requested.compatibility_flags, &consent.compatibility_flags),
        cpu_ms: min_workerd_limit(
            requested.cpu_ms,
            consent.cpu_ms,
            bookclerk_plugin_manifest::WorkerdLimits::DEFAULT_CPU_MS,
        ),
        subrequests: min_workerd_limit(
            requested.subrequests,
            consent.subrequests,
            bookclerk_plugin_manifest::WorkerdLimits::DEFAULT_SUBREQUESTS,
        ),
        disk_mib: min_budget(requested.disk_mib, consent.disk_mib, effective_disk_mib),
        memory_mib: min_budget(
            requested.memory_mib,
            consent.memory_mib,
            effective_memory_mib,
        ),
        cpu_rate_percent: min_budget(
            requested.cpu_rate_percent,
            consent.cpu_rate_percent,
            effective_cpu_rate_percent,
        ),
        extra_processes: min_budget(
            requested.extra_processes,
            consent.extra_processes,
            effective_extra_processes,
        ),
        approved_at: consent.approved_at.clone(),
        // The owner's approved setting destinations; each applies only while
        // a value still derives it.
        setting_destinations: if deny {
            std::collections::BTreeMap::new()
        } else {
            consent.setting_destinations.clone()
        },
        setting_network: crate::consent::SettingNetworkOverlay::default(),
    }
}

/// How this host stands on one owner plugin's request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteConsentState {
    /// Approved and the request is within what was reviewed: the guest
    /// runs with this grant.
    Consented(Box<PluginGrant>),
    /// Never approved (or revoked): waiting for the host's operator.
    Pending,
    /// Approved once, but the request now asks for more than was reviewed,
    /// cannot run without a scope this host denied, or names another archive.
    NeedsReapproval,
    /// The request or the stored approval does not parse; nothing runs.
    Invalid,
}

impl RemoteConsentState {
    /// The grant to run with, when consented.
    #[must_use]
    pub fn grant(&self) -> Option<&PluginGrant> {
        match self {
            Self::Consented(grant) => Some(grant),
            _ => None,
        }
    }

    /// Stable text for observations and listings.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Consented(_) => "consented",
            Self::Pending => "awaiting_host_consent",
            Self::NeedsReapproval => "awaiting_host_reapproval",
            Self::Invalid => "invalid_grant",
        }
    }
}

/// Parses a grant document, refusing one for another plugin.
fn parse_grant(json: &str, plugin_key: &str) -> Option<PluginGrant> {
    serde_json::from_str::<PluginGrant>(json)
        .ok()
        .filter(|grant| grant.plugin_key == plugin_key)
}

/// Evaluates a stored consent row's grants: the current request
/// (`requested_json`), the request as reviewed and the consent (both
/// `None` while unapproved).
#[must_use]
pub fn remote_consent_state(
    plugin_key: &str,
    requested_json: &str,
    reviewed_json: Option<&str>,
    consent_json: Option<&str>,
) -> RemoteConsentState {
    let Some(requested) = parse_grant(requested_json, plugin_key) else {
        return RemoteConsentState::Invalid;
    };
    let (Some(reviewed), Some(consent)) = (reviewed_json, consent_json) else {
        return RemoteConsentState::Pending;
    };
    let (Some(reviewed), Some(consent)) = (
        parse_grant(reviewed, plugin_key),
        parse_grant(consent, plugin_key),
    ) else {
        return RemoteConsentState::Invalid;
    };
    // A consent wider than what was reviewed is not one this module wrote.
    if !remote_request_within(&reviewed, &consent) {
        return RemoteConsentState::Invalid;
    }
    if !remote_request_within(&reviewed, &requested)
        || !refused_but_required(&reviewed, &consent, &requested).is_empty()
    {
        return RemoteConsentState::NeedsReapproval;
    }
    RemoteConsentState::Consented(Box::new(narrow_remote_grant(&requested, &consent)))
}

/// Evaluates a stored consent row: [`remote_consent_state`] over its
/// grants, except that an approval of another archive (the owner changed
/// the artifact URL or digest since the operator approved) needs approval
/// again, whatever the grant.
///
/// # Arguments
///
/// * `row` - The consent row as stored.
#[must_use]
pub fn remote_row_consent_state(
    row: &bookclerk_control_plane::RemotePluginConsent,
) -> RemoteConsentState {
    let state = remote_consent_state(
        &row.plugin_key,
        &row.requested_grant_json,
        row.approved_request_json.as_deref(),
        row.grant_json.as_deref(),
    );
    match state {
        RemoteConsentState::Consented(_)
            if !row.approved_artifact_matches(row.requested_artifact()) =>
        {
            RemoteConsentState::NeedsReapproval
        }
        other => other,
    }
}

/// The one JSON view of a consent row, shared by the operator API and the
/// CLI so both answer the same fields: the request (version, grant, the
/// archive this host would fetch, and its `request_digest`), the approval
/// (`approved_version`, `grant`, `approved_at`, `approved_by`), `revoked_at`,
/// `updated_at`, the `state` ([`remote_row_consent_state`]), and `pending`,
/// what the request asks for beyond the approval ([`remote_row_changes`]).
/// A stored grant that does not parse shows as `null`.
#[must_use]
pub fn remote_consent_view(
    row: &bookclerk_control_plane::RemotePluginConsent,
) -> serde_json::Value {
    let parse = |raw: Option<&str>| {
        raw.and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .unwrap_or(serde_json::Value::Null)
    };
    serde_json::json!({
        "library_id": row.parent_library_id,
        "plugin_key": row.plugin_key,
        "requested_version": row.requested_version,
        "requested_grant": parse(Some(&row.requested_grant_json)),
        "requested_artifact": {
            "url": row.requested_artifact_url,
            "archive_sha256": row.requested_artifact_sha256,
            "payload_root_sha256": row.requested_artifact_payload_sha256,
        },
        "request_digest": row.request_digest(),
        "approved_version": row.version,
        "grant": parse(row.grant_json.as_deref()),
        "approved_at": row.approved_at,
        "approved_by": row.approved_by,
        "revoked_at": row.revoked_at,
        "updated_at": row.updated_at,
        "state": remote_row_consent_state(row).as_str(),
        "pending": remote_row_changes(row),
    })
}

/// This host's own platform-bundled install of a plugin, as its provenance
/// check found it: what an owner's request for the same plugin is compared
/// with before it is approved without asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPlatformInstall {
    /// Payload-root digest of the bundled tree (from the provenance check).
    pub payload_root_sha256: String,
    /// The grant this host gives its own install without asking
    /// ([`crate::consent::consent_request`] of the bundled manifest): its
    /// budgets are this host's defaults for the plugin.
    pub request: PluginGrant,
}

/// True when a platform plugin's request may be approved without asking:
/// the key is a Bookclerk platform key, this host's own install of that key
/// (`local`, from this host's provenance check) is platform-bundled with
/// the same payload digest as the owner's artifact, the request stays
/// inside the platform envelope ([`crate::consent::is_platform_envelope`]),
/// and it asks for no larger budget (memory, disk, CPU, processes, workerd
/// CPU time and subrequests) than this host gives its own install. A
/// request with a larger budget waits for this host's operator.
#[must_use]
pub fn remote_platform_auto_approval(
    requested: &PluginGrant,
    owner_payload_root_sha256: &str,
    local: Option<&LocalPlatformInstall>,
) -> bool {
    let Ok(key) = bookclerk_plugin_catalog::PluginKey::parse(&requested.plugin_key) else {
        return false;
    };
    bookclerk_plugin_catalog::is_platform_plugin_key(&key)
        && local.is_some_and(|local| {
            !owner_payload_root_sha256.is_empty()
                && local.payload_root_sha256 == owner_payload_root_sha256
                && local.request.plugin_key == requested.plugin_key
                && !budget_wider(&local.request, requested)
        })
        && crate::consent::is_platform_envelope(requested)
}

/// Why [`approve_remote_request`] refused, by cause, so a caller (the
/// operator API) can tell "review again" from "fix the input" from "retry
/// later".
#[derive(Debug, thiserror::Error)]
pub enum RemoteApprovalError {
    /// No request is recorded for that library and plugin.
    #[error("{0}")]
    NotRequested(String),
    /// The recorded request is not the reviewed one (its digest differs),
    /// or it changed between the read and the write (the store's
    /// compare-and-swap), or an automatic approval met a revoke: review it
    /// again.
    #[error("{0}")]
    Conflict(String),
    /// The recorded request does not parse, the narrowing names something
    /// the request does not ask for, or a field is malformed.
    #[error("{0}")]
    Invalid(String),
    /// The store failed (a fault that may pass).
    #[error("{0}")]
    Store(String),
}

impl From<bookclerk_library::LibraryError> for RemoteApprovalError {
    fn from(err: bookclerk_library::LibraryError) -> Self {
        use bookclerk_library::LibraryError;
        match err {
            LibraryError::NotFound(detail) => Self::NotRequested(detail.to_string()),
            LibraryError::Conflict(detail) => Self::Conflict(detail),
            LibraryError::Invalid(detail) => Self::Invalid(detail),
            other => Self::Store(other.to_string()),
        }
    }
}

/// The scopes `row`'s request asks for that this host turned down in its
/// last approval of the plugin, for a caller that approves again without
/// asking about each scope. One the plugin now needs is not among them, so
/// its approval is asked for anew.
#[must_use]
pub fn remembered_scope_denials(
    row: &bookclerk_control_plane::RemotePluginConsent,
) -> BTreeSet<Scope> {
    let parse = |json: &str| {
        serde_json::from_str::<PluginGrant>(json)
            .ok()
            .filter(|grant| grant.plugin_key == row.plugin_key)
    };
    let approved = row.grant_json.as_deref().and_then(parse);
    let Some((approved, requested)) = approved.zip(parse(&row.requested_grant_json)) else {
        return BTreeSet::new();
    };
    requested
        .scopes
        .difference(&crate::consent::reasked_scopes(&approved, &requested))
        .cloned()
        .collect()
}

/// Approves the request recorded from `library_id` for `plugin_key`,
/// exactly as it was reviewed: `reviewed_digest` must be the recorded
/// request's digest
/// ([`bookclerk_control_plane::RemotePluginConsent::request_digest`],
/// shown with the request), and the consent is that request minus
/// `narrowing` ([`remote_consent`]). The write is a compare-and-swap on the
/// recorded request, so a request that changed after it was read is
/// refused rather than approved unseen.
///
/// # Arguments
///
/// * `store` - This host's library.
/// * `library_id` - Library id.
/// * `plugin_key` - Canonical plugin key.
/// * `reviewed_digest` - Digest of the request as the approver reviewed it.
/// * `narrowing` - What the approver takes out of the request.
/// * `approver` - Who approves (an automatic approval never overrides an
///   operator's revoke).
///
/// # Errors
///
/// Returns [`RemoteApprovalError::NotRequested`] when nothing is recorded,
/// [`RemoteApprovalError::Conflict`] when the recorded request is not the
/// reviewed one (its digest differs) or the store refuses the write (a
/// request that changed in between, or an automatic approval of a revoked
/// one), [`RemoteApprovalError::Invalid`] when it does not parse or the
/// narrowing names something it does not ask for, and
/// [`RemoteApprovalError::Store`] when a read or write fails.
pub async fn approve_remote_request(
    store: &bookclerk_library::LibraryStore,
    library_id: &str,
    plugin_key: &str,
    reviewed_digest: &str,
    narrowing: &RemoteNarrowing,
    approver: bookclerk_control_plane::RemoteApprover<'_>,
) -> std::result::Result<bookclerk_control_plane::RemotePluginConsent, RemoteApprovalError> {
    use bookclerk_control_plane::{
        approve_remote_plugin, load_remote_plugin_consent, RemoteApproval,
    };
    let row = load_remote_plugin_consent(store, library_id, plugin_key)
        .await
        .map_err(|err| RemoteApprovalError::Store(err.to_string()))?
        .ok_or_else(|| {
            RemoteApprovalError::NotRequested(format!(
                "library {library_id} has not asked to run {plugin_key} here"
            ))
        })?;
    let current = row.request_digest();
    if !reviewed_digest.trim().eq_ignore_ascii_case(&current) {
        return Err(RemoteApprovalError::Conflict(format!(
            "the request for {plugin_key} changed since it was reviewed (now version {}, \
             request {current}); review it again",
            row.requested_version
        )));
    }
    let requested = serde_json::from_str::<PluginGrant>(&row.requested_grant_json)
        .ok()
        .filter(|grant| grant.plugin_key == plugin_key)
        .ok_or_else(|| {
            RemoteApprovalError::Invalid("the recorded request does not parse".into())
        })?;
    let consent = remote_consent(&requested, narrowing)
        .map_err(|err| RemoteApprovalError::Invalid(err.to_string()))?;
    let grant_json = serde_json::to_string(&consent)
        .map_err(|err| RemoteApprovalError::Invalid(err.to_string()))?;
    Ok(approve_remote_plugin(
        store,
        &RemoteApproval {
            library_id,
            plugin_key,
            version: &row.requested_version,
            reviewed_request_json: &row.requested_grant_json,
            reviewed_artifact: row.requested_artifact(),
            grant_json: &grant_json,
            approver,
        },
    )
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_manifest::TcpGrant;

    fn requested() -> PluginGrant {
        PluginGrant {
            plugin_key: "path:file:///tmp/store#store".into(),
            plugin_id: "store".into(),
            entrypoints: ["storefront".to_string()].into(),
            network_mode: "outbound".into(),
            domains: [
                "api.store.example".to_string(),
                "cdn.store.example".to_string(),
            ]
            .into(),
            manifest_domains: [
                "api.store.example".to_string(),
                "cdn.store.example".to_string(),
            ]
            .into(),
            tcp: [TcpGrant {
                host: "db.store.example".into(),
                ports: vec![5432],
            }]
            .into(),
            bindings: ["config".to_string(), "secrets".to_string()].into(),
            memory_mib: Some(256),
            ..PluginGrant::empty()
        }
    }

    fn json(grant: &PluginGrant) -> String {
        serde_json::to_string(grant).unwrap()
    }

    #[test]
    fn changes_name_what_a_new_request_widens() {
        let reviewed = requested();
        assert!(remote_request_changes(&reviewed, &reviewed).is_empty());

        let mut wider = reviewed.clone();
        wider
            .domains
            .insert(bookclerk_plugin_manifest::ANY_PUBLIC_HOST.to_string());
        wider.tcp = [TcpGrant {
            host: "db.store.example".into(),
            ports: vec![5432, 6432],
        }]
        .into();
        wider.bindings.insert("kv:KV".into());
        wider.memory_mib = Some(1024);
        assert!(!remote_request_within(&reviewed, &wider));
        let lines = remote_request_changes(&reviewed, &wider);
        assert_eq!(lines[0], crate::PENDING_HEADER);
        for expected in [
            "  bindings: kv:KV",
            "  fetch hosts: any public website (*)",
            "  raw TCP connect: db.store.example:[5432,6432]",
            "  resource budgets: larger than reviewed",
        ] {
            assert!(lines.iter().any(|l| l == expected), "{expected}: {lines:?}");
        }

        // A domain the owner had denied when the host reviewed it, and now
        // asks for, is new to this host.
        let mut owner_denied = reviewed.clone();
        owner_denied
            .operator_denied_domains
            .insert("img.store.example".into());
        let mut asks_again = reviewed.clone();
        asks_again.domains.insert("img.store.example".into());
        assert!(remote_request_changes(&owner_denied, &asks_again)
            .iter()
            .any(|l| l == "  fetch hosts: img.store.example"));

        // Network turned on gets its own line under the header.
        let mut denied = reviewed.clone();
        denied.network_mode = "deny".into();
        let lines = remote_request_changes(&denied, &reviewed);
        assert_eq!(lines[0], crate::PENDING_HEADER);
        assert!(lines
            .iter()
            .any(|l| l == "  network: outbound (reviewed with network denied)"));

        // A narrower request changes nothing.
        let mut narrower = reviewed.clone();
        narrower.domains.remove("cdn.store.example");
        assert!(remote_request_changes(&reviewed, &narrower).is_empty());
    }

    /// A request with two optional scopes, or with the second one `required`.
    fn scoped(required: bool) -> PluginGrant {
        let key = bookclerk_plugin_catalog::PluginKey::parse("platform:bookclerk/store").unwrap();
        let manifest = bookclerk_plugin_manifest::PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "store"
version = "0.1.0"
runtime = "native"
command = "./guest"

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"

[[events.consumers]]
type = "progress_finished"
required = {required}
reason = "Archives finished books."
"#
        ))
        .unwrap();
        crate::consent_request(&manifest, &key)
    }

    #[test]
    fn a_denied_scope_stays_denied_until_the_plugin_cannot_run_without_it() {
        let request = scoped(false);
        let key = request.plugin_key.clone();
        let progress: Scope = "activity.progress:read".parse().unwrap();
        let deny = RemoteNarrowing {
            deny_scopes: [progress.clone()].into(),
            ..RemoteNarrowing::default()
        };
        let consent = remote_consent(&request, &deny).unwrap();
        let state = |now: &PluginGrant| {
            remote_consent_state(
                &key,
                &json(now),
                Some(&json(&request)),
                Some(&json(&consent)),
            )
        };
        let approved = state(&request);
        let grant = approved.grant().expect("consented");
        assert_eq!(
            grant.scopes,
            ["library.downloads:read".parse().unwrap()].into()
        );
        assert!(grant.refused_scopes.contains(&progress));

        // An approval that names no scope repeats the denial, except of one
        // the plugin now needs.
        let remembered = |now: &PluginGrant, consent: Option<String>| {
            remembered_scope_denials(&bookclerk_control_plane::RemotePluginConsent {
                parent_library_id: "lib".into(),
                plugin_key: key.clone(),
                requested_version: "0.1.0".into(),
                requested_grant_json: json(now),
                requested_artifact_url: String::new(),
                requested_artifact_sha256: String::new(),
                requested_artifact_payload_sha256: String::new(),
                version: None,
                approved_request_json: None,
                approved_artifact_url: None,
                approved_artifact_sha256: None,
                approved_artifact_payload_sha256: None,
                grant_json: consent,
                approved_at: None,
                approved_by: None,
                revoked_at: None,
                updated_at: String::new(),
            })
        };
        assert_eq!(
            remembered(&request, Some(json(&consent))),
            [progress.clone()].into()
        );
        assert!(remembered(&request, None).is_empty());
        assert!(remembered(&scoped(true), Some(json(&consent))).is_empty());

        // The owner's next version needs what this host denied.
        let needs = scoped(true);
        assert_eq!(state(&needs), RemoteConsentState::NeedsReapproval);
        assert_eq!(
            refused_but_required(&request, &consent, &needs),
            [progress].into()
        );
        // And a request that needs it cannot be approved without it.
        assert!(remote_consent(&needs, &deny).is_err());
    }

    #[test]
    fn a_host_narrows_but_never_widens() {
        let request = requested();
        let consent = remote_consent(
            &request,
            &RemoteNarrowing {
                deny_domains: ["cdn.store.example".to_string()].into(),
                ..RemoteNarrowing::default()
            },
        )
        .unwrap();
        let effective = narrow_remote_grant(&request, &consent);
        assert_eq!(effective.domains, ["api.store.example".to_string()].into());
        assert!(effective
            .operator_denied_domains
            .contains("cdn.store.example"));
        assert!(remote_request_within(&request, &effective));
        // The spawn path re-evaluates the manifest; the denial holds.
        let respawn = crate::effective_grant(&effective, &request);
        assert!(
            !respawn.domains.contains("cdn.store.example"),
            "{respawn:?}"
        );

        // A consent cannot add what the request lacks.
        let mut wider = consent.clone();
        wider.domains.insert("evil.example".into());
        wider.bindings.insert("oauth".into());
        let effective = narrow_remote_grant(&request, &wider);
        assert!(!effective.domains.contains("evil.example"));
        assert!(!effective.bindings.contains("oauth"));
        assert!(matches!(
            remote_consent_state(
                &request.plugin_key,
                &json(&request),
                Some(&json(&request)),
                Some(&json(&wider))
            ),
            RemoteConsentState::Invalid
        ));

        // A narrowing that names nothing requested is refused.
        assert!(remote_consent(
            &request,
            &RemoteNarrowing {
                deny_domains: ["typo.example".to_string()].into(),
                ..RemoteNarrowing::default()
            }
        )
        .is_err());

        // The own-agent hosts are intersected like any destination.
        let mut agent_request = request.clone();
        agent_request.own_user_agent_hosts = Some(["api.store.example".to_string()].into());
        agent_request.own_user_agent_reason = Some("App API.".into());
        let mut agent_consent =
            remote_consent(&agent_request, &RemoteNarrowing::default()).unwrap();
        let effective = narrow_remote_grant(&agent_request, &agent_consent);
        assert_eq!(
            effective.own_user_agent_hosts,
            Some(["api.store.example".to_string()].into())
        );
        assert_eq!(effective.own_user_agent_reason.as_deref(), Some("App API."));
        agent_consent.own_user_agent_hosts = Some(BTreeSet::new());
        let effective = narrow_remote_grant(&agent_request, &agent_consent);
        assert_eq!(effective.own_user_agent_hosts, Some(BTreeSet::new()));
        let off = remote_consent(
            &agent_request,
            &RemoteNarrowing {
                deny_network: true,
                ..RemoteNarrowing::default()
            },
        )
        .unwrap();
        assert_eq!(off.own_user_agent_hosts, Some(BTreeSet::new()));
        assert_eq!(
            narrow_remote_grant(&agent_request, &off).own_user_agent_hosts,
            Some(BTreeSet::new())
        );
        assert!(narrow_remote_grant(&agent_request, &off)
            .egress_policy()
            .own_user_agent_hosts
            .is_empty());

        // The operator can refuse one host and keep the others; the
        // refused host is answered, so the same request stays covered.
        let mut two = agent_request.clone();
        two.own_user_agent_hosts = Some(
            [
                "api.store.example".to_string(),
                "cdn.store.example".to_string(),
            ]
            .into(),
        );
        let refused = remote_consent(
            &two,
            &RemoteNarrowing {
                deny_own_user_agent_hosts: ["cdn.store.example".to_string()].into(),
                ..RemoteNarrowing::default()
            },
        )
        .unwrap();
        assert_eq!(
            refused.own_user_agent_hosts,
            Some(["api.store.example".to_string()].into())
        );
        assert!(refused
            .own_user_agent_refused_hosts
            .contains("cdn.store.example"));
        assert!(remote_request_within(&refused, &two));
        assert_eq!(
            narrow_remote_grant(&two, &refused)
                .egress_policy()
                .own_user_agent_hosts,
            vec!["api.store.example".to_string()]
        );
        assert!(remote_consent(
            &two,
            &RemoteNarrowing {
                deny_own_user_agent_hosts: ["typo.example".to_string()].into(),
                ..RemoteNarrowing::default()
            }
        )
        .is_err());

        // Refusing a host that an approved wildcard still covers is refused.
        let mut overlap = agent_request.clone();
        overlap.own_user_agent_hosts = Some(
            [
                "*.store.example".to_string(),
                "api.store.example".to_string(),
            ]
            .into(),
        );
        assert!(remote_consent(
            &overlap,
            &RemoteNarrowing {
                deny_own_user_agent_hosts: ["api.store.example".to_string()].into(),
                ..RemoteNarrowing::default()
            }
        )
        .is_err());
        // With network access off the overlap is moot and the refusal stands.
        let overlap_off = remote_consent(
            &overlap,
            &RemoteNarrowing {
                deny_network: true,
                deny_own_user_agent_hosts: ["api.store.example".to_string()].into(),
                ..RemoteNarrowing::default()
            },
        )
        .unwrap();
        assert_eq!(overlap_off.network_mode, "deny");
        assert_eq!(overlap_off.own_user_agent_hosts, Some(BTreeSet::new()));
        assert!(remote_consent(
            &overlap,
            &RemoteNarrowing {
                deny_network: true,
                deny_own_user_agent_hosts: ["typo.example".to_string()].into(),
                ..RemoteNarrowing::default()
            }
        )
        .is_err());

        // A host the owner withdraws is gone from the stored grant, even
        // though the reviewed consent approved it.
        let both_hosts = remote_consent(&two, &RemoteNarrowing::default()).unwrap();
        let stored = narrow_remote_grant(&agent_request, &both_hosts);
        let reread: PluginGrant =
            serde_json::from_str(&serde_json::to_string(&stored).unwrap()).unwrap();
        assert_eq!(
            reread.egress_policy().own_user_agent_hosts,
            vec!["api.store.example".to_string()]
        );

        // A consent reviewed before the permission existed keeps the
        // declared hosts and still covers the request.
        let mut legacy = remote_consent(&agent_request, &RemoteNarrowing::default()).unwrap();
        legacy.own_user_agent_hosts = None;
        assert!(remote_request_within(&legacy, &agent_request));
        let effective = narrow_remote_grant(&agent_request, &legacy);
        assert_eq!(
            effective.own_user_agent_hosts,
            Some(["api.store.example".to_string()].into())
        );
        assert_eq!(
            effective.egress_policy().own_user_agent_hosts,
            vec!["api.store.example".to_string()]
        );

        // An owner grant from before the permission stays legacy end to
        // end, so spawn keeps the hosts the manifest declares.
        let mut legacy_owner = agent_request.clone();
        legacy_owner.own_user_agent_hosts = None;
        let legacy_consent = remote_consent(&legacy_owner, &RemoteNarrowing::default()).unwrap();
        assert_eq!(legacy_consent.own_user_agent_hosts, None);
        let stored = narrow_remote_grant(&legacy_owner, &legacy_consent);
        assert_eq!(stored.own_user_agent_hosts, None);
        let mut declared = stored.clone();
        declared.declared_own_user_agent_hosts = Some(["api.store.example".to_string()].into());
        assert_eq!(
            declared.effective_own_user_agent_hosts(),
            ["api.store.example".to_string()].into()
        );

        // Network off clears every destination.
        let off = remote_consent(
            &request,
            &RemoteNarrowing {
                deny_network: true,
                deny_bindings: ["secrets".to_string()].into(),
                ..RemoteNarrowing::default()
            },
        )
        .unwrap();
        let effective = narrow_remote_grant(&request, &off);
        assert_eq!(effective.network_mode, "deny");
        assert!(effective.domains.is_empty() && effective.tcp.is_empty());
        assert!(!effective.bindings.contains("secrets"));
        assert_eq!(
            crate::effective_grant(&effective, &request)
                .egress_policy()
                .mode,
            bookclerk_plugin_manifest::NetworkMode::Deny
        );
    }

    #[test]
    fn a_wider_version_needs_approval_again() {
        let reviewed = requested();
        let consent = remote_consent(&reviewed, &RemoteNarrowing::default()).unwrap();
        let state = |request: &PluginGrant| {
            remote_consent_state(
                &reviewed.plugin_key,
                &json(request),
                Some(&json(&reviewed)),
                Some(&json(&consent)),
            )
        };
        assert!(state(&reviewed).grant().is_some());

        // Narrower or equal: carried forward.
        let mut narrower = reviewed.clone();
        narrower.domains.remove("cdn.store.example");
        let carried = state(&narrower);
        assert_eq!(
            carried.grant().unwrap().domains,
            ["api.store.example".to_string()].into()
        );

        let mut wider_domain = reviewed.clone();
        wider_domain.domains.insert("tracker.example".into());
        let mut wider_binding = reviewed.clone();
        wider_binding.bindings.insert("oauth".into());
        let mut wider_budget = reviewed.clone();
        wider_budget.memory_mib = Some(4096);
        let mut redirects = reviewed.clone();
        redirects.allow_undeclared_public_redirects = true;
        let mut own_agent = reviewed.clone();
        own_agent.own_user_agent_hosts = Some(["api.store.example".to_string()].into());
        let mut other_plugin = reviewed.clone();
        other_plugin.plugin_key = "path:file:///tmp/other#other".into();
        for wider in [
            wider_domain,
            wider_binding,
            wider_budget,
            redirects,
            own_agent,
        ] {
            assert_eq!(state(&wider), RemoteConsentState::NeedsReapproval);
        }
        assert_eq!(state(&other_plugin), RemoteConsentState::Invalid);

        // Unapproved and malformed rows run nothing.
        assert_eq!(
            remote_consent_state(&reviewed.plugin_key, &json(&reviewed), None, None),
            RemoteConsentState::Pending
        );
        assert_eq!(
            remote_consent_state(&reviewed.plugin_key, "{", None, None),
            RemoteConsentState::Invalid
        );
        let mut outbound_from_deny = reviewed.clone();
        let mut deny_reviewed = reviewed.clone();
        deny_reviewed.network_mode = "deny".into();
        deny_reviewed.domains.clear();
        deny_reviewed.tcp.clear();
        outbound_from_deny.domains.clear();
        outbound_from_deny.tcp.clear();
        assert!(!remote_request_within(&deny_reviewed, &outbound_from_deny));
    }

    #[test]
    fn an_unset_budget_reads_as_its_default_not_as_the_smallest() {
        use bookclerk_plugin_manifest::WorkerdLimits;
        let mut reviewed = requested();
        reviewed.cpu_rate_percent = Some(10);
        reviewed.extra_processes = Some(0);
        reviewed.cpu_ms = Some(1_000);
        reviewed.subrequests = Some(5);
        let consent = remote_consent(&reviewed, &RemoteNarrowing::default()).unwrap();
        let state = |request: &PluginGrant| {
            remote_consent_state(
                &reviewed.plugin_key,
                &json(request),
                Some(&json(&reviewed)),
                Some(&json(&consent)),
            )
        };
        assert!(state(&reviewed).grant().is_some());

        // Dropping a field leaves the default (80% CPU, 2 extra
        // processes) or the manifest's limit, wider than what was reviewed.
        let mut no_rate = reviewed.clone();
        no_rate.cpu_rate_percent = None;
        let mut no_processes = reviewed.clone();
        no_processes.extra_processes = None;
        let mut no_cpu_ms = reviewed.clone();
        no_cpu_ms.cpu_ms = None;
        let mut zero_cpu_ms = reviewed.clone();
        zero_cpu_ms.cpu_ms = Some(0);
        let mut no_subrequests = reviewed.clone();
        no_subrequests.subrequests = None;
        for wider in [
            no_rate,
            no_processes,
            no_cpu_ms,
            zero_cpu_ms,
            no_subrequests,
        ] {
            assert_eq!(
                state(&wider),
                RemoteConsentState::NeedsReapproval,
                "{wider:?}"
            );
        }

        // A field set to its default where the review left it unset is
        // no wider.
        let mut unset = requested();
        unset.cpu_rate_percent = None;
        unset.extra_processes = None;
        let mut at_default = unset.clone();
        at_default.cpu_rate_percent = Some(effective_cpu_rate_percent(None));
        at_default.extra_processes = Some(effective_extra_processes(None));
        assert!(remote_request_within(&unset, &at_default));
        at_default.extra_processes = Some(effective_extra_processes(None) + 1);
        assert!(!remote_request_within(&unset, &at_default));

        // The run grant takes the smaller effective value: an unset side
        // counts as its default, and `cpu_ms = 0` as the workerd default.
        let mut asks = requested();
        asks.cpu_rate_percent = Some(effective_cpu_rate_percent(None) + 1);
        asks.cpu_ms = Some(0);
        let mut allows = asks.clone();
        allows.cpu_rate_percent = None;
        allows.cpu_ms = Some(10);
        let narrowed = narrow_remote_grant(&asks, &allows);
        assert_eq!(
            narrowed.cpu_rate_percent,
            Some(effective_cpu_rate_percent(None))
        );
        assert_eq!(narrowed.cpu_ms, Some(10));
        const { assert!(WorkerdLimits::DEFAULT_CPU_MS > 10) };
    }

    /// The archive the owner deploys in these tests.
    const ARTIFACT: bookclerk_control_plane::RemoteArtifactRef<'static> =
        bookclerk_control_plane::RemoteArtifactRef {
            url: "https://registry.example/store-1.0.0.tar.gz",
            archive_sha256: "ab",
            payload_root_sha256: "ef",
        };

    async fn memory_store() -> bookclerk_library::LibraryStore {
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        bookclerk_library::apply_host_schema(&db).await.unwrap();
        bookclerk_library::LibraryStore::from_connection(db)
    }

    #[tokio::test]
    async fn another_archive_needs_approval_again() {
        use bookclerk_control_plane::{
            record_remote_plugin_request, RemoteApprover, RemoteArtifactRef,
        };
        let store = memory_store().await;
        let grant = json(&requested());
        let key = requested().plugin_key;
        let recorded =
            record_remote_plugin_request(&store, "library-a", &key, "1.0.0", &grant, ARTIFACT)
                .await
                .unwrap();
        let approved = approve_remote_request(
            &store,
            "library-a",
            &key,
            &recorded.request_digest(),
            &RemoteNarrowing::default(),
            RemoteApprover::Operator("operator"),
        )
        .await
        .unwrap();
        assert!(matches!(
            remote_row_consent_state(&approved),
            RemoteConsentState::Consented(_)
        ));

        // The owner keeps the version and grant but points the download
        // elsewhere: the approval no longer holds.
        for moved in [
            RemoteArtifactRef {
                url: "https://10.0.0.5/store.tar.gz",
                ..ARTIFACT
            },
            RemoteArtifactRef {
                archive_sha256: "cd",
                ..ARTIFACT
            },
            // The payload digest keys the version cache, whose hit skips the
            // fetch: pointing it at another cached tree needs approval too.
            RemoteArtifactRef {
                payload_root_sha256: "cd",
                ..ARTIFACT
            },
        ] {
            let now =
                record_remote_plugin_request(&store, "library-a", &key, "1.0.0", &grant, moved)
                    .await
                    .unwrap();
            assert_eq!(
                remote_row_consent_state(&now),
                RemoteConsentState::NeedsReapproval
            );
            assert_ne!(now.request_digest(), recorded.request_digest());
        }
        // Pointing it back restores what was approved.
        let back =
            record_remote_plugin_request(&store, "library-a", &key, "1.0.0", &grant, ARTIFACT)
                .await
                .unwrap();
        assert!(matches!(
            remote_row_consent_state(&back),
            RemoteConsentState::Consented(_)
        ));
    }

    #[tokio::test]
    async fn an_approval_names_the_exact_request_it_reviewed() {
        use bookclerk_control_plane::{
            load_remote_plugin_consent, record_remote_plugin_request, revoke_remote_plugin,
            RemoteApprover,
        };
        let store = memory_store().await;
        let reviewed = requested();
        let key = reviewed.plugin_key.clone();
        let seen = record_remote_plugin_request(
            &store,
            "library-a",
            &key,
            "1.0.0",
            &json(&reviewed),
            ARTIFACT,
        )
        .await
        .unwrap()
        .request_digest();

        // The owner widens the grant under the same version after the
        // operator looked: the reviewed digest no longer matches.
        let mut changed = reviewed.clone();
        changed.domains.insert("tracker.example".into());
        let now = record_remote_plugin_request(
            &store,
            "library-a",
            &key,
            "1.0.0",
            &json(&changed),
            ARTIFACT,
        )
        .await
        .unwrap();
        assert_ne!(now.request_digest(), seen);
        let operator = RemoteApprover::Operator("operator");
        let refused = approve_remote_request(
            &store,
            "library-a",
            &key,
            &seen,
            &RemoteNarrowing::default(),
            operator,
        )
        .await
        .unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("changed since it was reviewed"),
            "{refused}"
        );
        assert!(matches!(refused, RemoteApprovalError::Conflict(_)));
        assert!(matches!(
            approve_remote_request(
                &store,
                "library-b",
                &key,
                &seen,
                &RemoteNarrowing::default(),
                operator,
            )
            .await,
            Err(RemoteApprovalError::NotRequested(_))
        ));
        assert!(matches!(
            approve_remote_request(
                &store,
                "library-a",
                &key,
                &now.request_digest(),
                &RemoteNarrowing {
                    deny_domains: ["not.requested.example".to_string()].into(),
                    ..RemoteNarrowing::default()
                },
                operator,
            )
            .await,
            Err(RemoteApprovalError::Invalid(_))
        ));
        assert!(!load_remote_plugin_consent(&store, "library-a", &key)
            .await
            .unwrap()
            .unwrap()
            .is_approved());
        for blank in ["", "  "] {
            assert!(approve_remote_request(
                &store,
                "library-a",
                &key,
                blank,
                &RemoteNarrowing::default(),
                operator,
            )
            .await
            .is_err());
        }

        // Approving what is recorded now stores exactly that request.
        let approved = approve_remote_request(
            &store,
            "library-a",
            &key,
            &now.request_digest().to_ascii_uppercase(),
            &RemoteNarrowing::default(),
            operator,
        )
        .await
        .unwrap();
        assert_eq!(
            approved.approved_request_json.as_deref(),
            Some(json(&changed).as_str())
        );

        // After a revoke only the operator approves again.
        revoke_remote_plugin(&store, "library-a", &key)
            .await
            .unwrap()
            .unwrap();
        assert!(approve_remote_request(
            &store,
            "library-a",
            &key,
            &approved.request_digest(),
            &RemoteNarrowing::default(),
            RemoteApprover::Platform,
        )
        .await
        .is_err());
    }

    #[test]
    fn platform_plugins_auto_approve_only_when_bundled_here() {
        let platform = PluginGrant {
            plugin_key: "platform:bookclerk/bookclerk-plugin-database-sqlite".into(),
            plugin_id: "sqlite".into(),
            bindings: ["config".to_string()].into(),
            ..PluginGrant::empty()
        };
        let key = bookclerk_plugin_catalog::PluginKey::parse(&platform.plugin_key).unwrap();
        assert!(bookclerk_plugin_catalog::is_platform_plugin_key(&key));
        let local = |payload: &str| LocalPlatformInstall {
            payload_root_sha256: payload.into(),
            request: platform.clone(),
        };
        assert!(remote_platform_auto_approval(
            &platform,
            "abc",
            Some(&local("abc"))
        ));
        assert!(!remote_platform_auto_approval(
            &platform,
            "abc",
            Some(&local("def"))
        ));
        assert!(!remote_platform_auto_approval(&platform, "abc", None));
        assert!(!remote_platform_auto_approval(
            &platform,
            "",
            Some(&local(""))
        ));
        let mut networked = platform.clone();
        networked.network_mode = "outbound".into();
        networked.domains.insert("x.example".into());
        assert!(!remote_platform_auto_approval(
            &networked,
            "abc",
            Some(&local("abc"))
        ));
        // The media downloader may reach public websites, so an owner's
        // request for it needs no operator where the same build is bundled.
        let mut media = networked.clone();
        media.plugin_key = "platform:bookclerk/bookclerk-plugin-media-download".into();
        media.plugin_id = "media_download".into();
        media.domains = ["*".to_string()].into();
        let media_here = |payload: &str| LocalPlatformInstall {
            payload_root_sha256: payload.into(),
            request: media.clone(),
        };
        assert!(remote_platform_auto_approval(
            &media,
            "abc",
            Some(&media_here("abc"))
        ));
        assert!(!remote_platform_auto_approval(
            &media,
            "abc",
            Some(&media_here("def"))
        ));
        let store = requested();
        assert!(!remote_platform_auto_approval(
            &store,
            "abc",
            Some(&local("abc"))
        ));
        // Another plugin's install here does not vouch for this one.
        let mut other = local("abc");
        other.request.plugin_key = "platform:bookclerk/bookclerk-plugin-local".into();
        assert!(!remote_platform_auto_approval(
            &platform,
            "abc",
            Some(&other)
        ));
    }

    #[test]
    fn platform_plugins_auto_approve_only_within_this_hosts_budgets() {
        let own = PluginGrant {
            plugin_key: "platform:bookclerk/bookclerk-plugin-database-sqlite".into(),
            plugin_id: "sqlite".into(),
            bindings: ["config".to_string()].into(),
            memory_mib: Some(256),
            disk_mib: Some(64),
            cpu_ms: Some(30_000),
            subrequests: Some(50),
            ..PluginGrant::empty()
        };
        let local = LocalPlatformInstall {
            payload_root_sha256: "abc".into(),
            request: own.clone(),
        };
        let approves =
            |requested: &PluginGrant| remote_platform_auto_approval(requested, "abc", Some(&local));
        assert!(approves(&own), "the same budgets");
        let mut smaller = own.clone();
        smaller.memory_mib = Some(128);
        assert!(approves(&smaller), "a smaller budget");
        let wider: [fn(&mut PluginGrant); 6] = [
            |g| g.memory_mib = Some(4096),
            |g| g.disk_mib = Some(1024),
            |g| g.cpu_rate_percent = Some(400),
            |g| g.extra_processes = Some(64),
            |g| g.cpu_ms = Some(120_000),
            |g| g.subrequests = None,
        ];
        for widen in wider {
            let mut requested = own.clone();
            widen(&mut requested);
            assert!(
                !approves(&requested),
                "a larger budget waits for the operator: {requested:?}"
            );
        }
    }
}
