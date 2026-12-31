//! `bookclerk nodes`: the library's nodes, their placement labels, their
//! owners, and branch-node enrollment links.
//!
//! Reads and writes the library database directly, like `plugins`. Label
//! changes wake the library scheduler through every node's queue.
//!
//! An enrollment link's secret is printed once, inside the link's URL
//! fragment, and never logged or written anywhere else.

use std::collections::BTreeMap;

use bookclerk_config::Config;
use bookclerk_control_plane::{
    effective_node_labels, list_enrollment_links, list_node_statuses, list_nodes, load_node,
    load_node_runtime, mint_enrollment_link, revoke_enrollment_link, revoke_node_credential,
    set_node_labels, set_node_owner, update_node_runtime, BranchRelationship, ConfigActor,
    EnrollmentActor, EnrollmentLink, NodeKind, NodeRuntimeSettingsV1, NodeStatus,
};
use bookclerk_library::UserRecord;
use clap::Subcommand;
use serde_json::json;

use crate::format_out::{emit, OutputFormat};

/// `bookclerk nodes set --gpu`: whether plugins on a node may be given its
/// graphics card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum GpuSwitch {
    /// Offer the card to a plugin that asks for one and is allowed it.
    On,
    /// Keep the card out of every plugin's jail.
    Off,
}

#[derive(Debug, Subcommand)]
/// `bookclerk nodes` verbs.
pub enum NodesCommand {
    /// Every registered node: liveness, artifact target, and labels.
    List,
    /// Set a node's scheduling budget or drain it. Applies at that node's
    /// next heartbeat.
    Set {
        /// Node id (default: this node).
        node: Option<String>,
        /// Share of detected CPU the scheduler may commit here (1-100).
        #[arg(long, value_name = "PERCENT")]
        cpu_budget: Option<u8>,
        /// Share of detected memory the scheduler may commit here (1-100).
        #[arg(long, value_name = "PERCENT")]
        memory_budget: Option<u8>,
        /// Place nothing new here and move scheduled replicas away.
        #[arg(long, conflicts_with = "undrain")]
        drain: bool,
        /// Accept scheduled replicas again.
        #[arg(long)]
        undrain: bool,
        /// Operator label for the node.
        #[arg(long)]
        label: Option<String>,
        /// Disk space, in bytes, this node's image caches may use,
        /// overriding the library's `cache.budget_bytes` (16 MiB to 1 TiB).
        #[arg(long, value_name = "BYTES", conflicts_with = "library_cache_budget")]
        cache_budget: Option<u64>,
        /// Drop this node's cache budget override and follow the library's.
        #[arg(long)]
        library_cache_budget: bool,
        /// Whether plugins on this node may be given its graphics card:
        /// `off` keeps the card out of every plugin's jail.
        #[arg(long, value_enum, value_name = "SWITCH")]
        gpu: Option<GpuSwitch>,
    },
    /// Add or remove placement labels on a node (`nas`, `zone=eu`).
    Label {
        /// Node id (default: this node).
        node: Option<String>,
        /// Label to add. Repeatable.
        #[arg(long = "add", value_name = "LABEL")]
        add: Vec<String>,
        /// Label to remove. Repeatable.
        #[arg(long = "remove", value_name = "LABEL")]
        remove: Vec<String>,
        /// Start from no labels (then apply `--add`).
        #[arg(long)]
        clear: bool,
    },
    /// Assign a node to the user who administers it, or clear its owner. The
    /// owner (any active user) may then change the node's budgets, drain
    /// switch, and name. Work the node is trusted with still follows the
    /// owner's role.
    Owner {
        /// Node id (default: this node).
        node: Option<String>,
        /// Login name or user id.
        #[arg(long, value_name = "USER", required_unless_present = "clear")]
        user: Option<String>,
        /// Remove the node's owner.
        #[arg(long, conflicts_with = "user")]
        clear: bool,
    },
    /// Mint a single-use link that enrolls one branch node for a user. The
    /// link (with its secret in the URL fragment) is printed once.
    Invite {
        /// Login name or user id of the user who will own the branch node.
        #[arg(long, value_name = "USER")]
        user: String,
        /// How long the link stays valid (`30m`, `24h`, `7d`; 5m to 7d).
        #[arg(long, default_value = "24h")]
        ttl: String,
        /// Label shown in `nodes invites list`.
        #[arg(long, default_value = "")]
        label: String,
    },
    /// List or revoke enrollment links.
    Invites {
        #[command(subcommand)]
        /// Invites verb.
        command: InvitesCommand,
    },
    /// Revoke an enrolled branch node's credential. Its connection closes and
    /// it receives no more work.
    Revoke {
        /// Branch node id.
        node: String,
    },
}

#[derive(Debug, Subcommand)]
/// `bookclerk nodes invites` verbs.
pub enum InvitesCommand {
    /// Every enrollment link and its state. Secrets are never shown again.
    List,
    /// Revoke a link that was not redeemed yet.
    Revoke {
        /// Link id.
        link_id: String,
    },
}

/// Operator actor for enrollment commands.
fn cli_enrollment_actor() -> EnrollmentActor {
    EnrollmentActor::Operator { id: "cli".into() }
}

/// Parses `90s`, `30m`, `24h`, or `7d`.
///
/// # Errors
///
/// Returns an error for any other spelling.
fn parse_ttl(raw: &str) -> anyhow::Result<std::time::Duration> {
    let raw = raw.trim();
    let split = raw
        .find(|ch: char| !ch.is_ascii_digit())
        .ok_or_else(|| anyhow::anyhow!("--ttl needs a unit: s, m, h, or d (e.g. 24h)"))?;
    let (number, unit) = raw.split_at(split);
    let number: u64 = number
        .parse()
        .map_err(|_| anyhow::anyhow!("--ttl must start with a number (e.g. 24h)"))?;
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => 24 * 60 * 60,
        _ => anyhow::bail!("--ttl unit must be s, m, h, or d (e.g. 24h)"),
    };
    let total = number
        .checked_mul(seconds)
        .ok_or_else(|| anyhow::anyhow!("--ttl is too long"))?;
    Ok(std::time::Duration::from_secs(total))
}

/// SPKI pin an enrollment link must carry: the self-signed node API
/// certificate's in `self_signed` mode, none otherwise.
///
/// # Arguments
///
/// * `config` - Loaded configuration (mode and files directory).
///
/// # Returns
///
/// `Some(pin)` in `self_signed` mode, `None` in every other mode.
///
/// # Errors
///
/// Fails in `self_signed` mode while the pin cannot be read, so no link a
/// host cannot verify is minted.
fn invite_spki_pin(config: &Config) -> anyhow::Result<Option<String>> {
    if config.daemon.node_api.mode != bookclerk_config::NodeApiMode::SelfSigned {
        return Ok(None);
    }
    bookclerk_config::read_node_api_spki_pin(&config.paths().files_dir)
        .map(Some)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no self-signed node API certificate yet: start bookclerkd once so it \
                 writes the pin, then mint the invite"
            )
        })
}

/// Origin that enrollment links point at: `integrations.public_origin`,
/// else the origin the library's active ingress serves under, else this
/// node's loopback listener.
async fn invite_origin(config: &Config, store: &bookclerk_library::LibraryStore) -> (String, bool) {
    let configured = config
        .integrations
        .public_origin
        .as_deref()
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(str::to_owned);
    let ingress = match configured {
        Some(_) => None,
        None => bookclerk_control_plane::ingress_settings(store)
            .await
            .ok()
            .and_then(|settings| settings.serving_origin().map(str::to_owned)),
    };
    match configured.or(ingress) {
        Some(origin) => (origin.trim_end_matches('/').to_string(), true),
        None => (config.daemon.listen.localhost_origin(), false),
    }
}

/// JSON for one link; never includes the secret or its hash.
fn link_json(link: &EnrollmentLink, now: chrono::DateTime<chrono::Utc>) -> serde_json::Value {
    json!({
        "link_id": link.link_id,
        "for_user_id": link.for_user_id,
        "label": link.label,
        "created_by": link.created_by,
        "created_at": link.created_at,
        "expires_at": link.expires_at,
        "redeemed_at": link.redeemed_at,
        "redeemed_node_id": link.redeemed_node_id,
        "revoked_at": link.revoked_at,
        "state": link.state(now),
    })
}

/// Dispatches a nodes verb.
///
/// # Errors
///
/// Returns an error when the library cannot be opened, the node is unknown,
/// or a label is invalid.
pub async fn run(
    command: NodesCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let plane = crate::registry::open_host(config).await?;
    let store = &plane.store;
    let this_node = plane.node_id().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let statuses: std::collections::HashMap<String, NodeStatus> = list_node_statuses(store)
        .await?
        .into_iter()
        .map(|status| (status.node_id.clone(), status))
        .collect();
    match command {
        NodesCommand::List => {
            let nodes = list_nodes(store).await?;
            let mut rows = Vec::new();
            for node in &nodes {
                let status = statuses.get(&node.node_id);
                let runtime = match load_node_runtime(store, &node.node_id).await {
                    Ok(document) => document.body,
                    Err(bookclerk_library::LibraryError::NotFound(_)) => {
                        NodeRuntimeSettingsV1::new()
                    }
                    Err(err) => return Err(err.into()),
                };
                rows.push(json!({
                    "node_id": node.node_id,
                    "kind": node.kind.as_str(),
                    "relationship": BranchRelationship::of(
                        node.kind,
                        status.and_then(|s| s.public_origin.as_deref()),
                    )
                    .as_str(),
                    "owner_user_id": node.owner_user_id,
                    "this_node": node.node_id == this_node,
                    "live": status.is_some_and(|s| s.is_live(now_ms)),
                    "target": node.target,
                    "labels": node.labels,
                    "implicit_labels": effective_node_labels(node)
                        .into_iter()
                        .filter(|label| !node.labels.contains(label))
                        .collect::<Vec<_>>(),
                    "runtime": runtime,
                    "status": status,
                    "software_version": node.software_version,
                }));
            }
            // Text output names each owner rather than printing user ids.
            let mut owners = BTreeMap::new();
            for node in &nodes {
                if let Some(user_id) = node.owner_user_id {
                    owners.insert(node.node_id.clone(), owner_label(store, user_id).await?);
                }
            }
            emit(format, &json!({ "nodes": rows }), || {
                for node in &nodes {
                    let status = statuses.get(&node.node_id);
                    println!(
                        "{}{} {} target={} labels={}",
                        node.node_id,
                        if node.node_id == this_node {
                            " (this node)"
                        } else {
                            ""
                        },
                        if status.is_some_and(|s| s.is_live(now_ms)) {
                            "live"
                        } else {
                            "not-live"
                        },
                        if node.target.is_empty() {
                            "-"
                        } else {
                            node.target.as_str()
                        },
                        if node.labels.is_empty() {
                            "-".to_string()
                        } else {
                            node.labels.join(",")
                        }
                    );
                    println!(
                        "  {}, owner {}",
                        relationship_text(node.kind, status),
                        owners.get(&node.node_id).map_or("-", String::as_str)
                    );
                    for line in heartbeat_lines(status, now_ms) {
                        println!("  {line}");
                    }
                }
            })
        }
        NodesCommand::Set {
            node,
            cpu_budget,
            memory_budget,
            drain,
            undrain,
            label,
            cache_budget,
            library_cache_budget,
            gpu,
        } => {
            let node_id = node.unwrap_or_else(|| this_node.clone());
            load_node(store, &node_id).await?;
            let document = update_node_runtime(
                store,
                &ConfigActor::Operator { id: "cli".into() },
                &node_id,
                |runtime| {
                    if let Some(percent) = cpu_budget {
                        runtime.cpu_budget_percent = percent;
                    }
                    if let Some(percent) = memory_budget {
                        runtime.memory_budget_percent = percent;
                    }
                    if drain {
                        runtime.schedulable = false;
                    }
                    if undrain {
                        runtime.schedulable = true;
                    }
                    if let Some(label) = &label {
                        runtime.label.clone_from(label);
                    }
                    if cache_budget.is_some() {
                        runtime.cache_budget_bytes = cache_budget;
                    }
                    if library_cache_budget {
                        runtime.cache_budget_bytes = None;
                    }
                    if let Some(switch) = gpu {
                        runtime.gpu = switch == GpuSwitch::On;
                    }
                },
            )
            .await?;
            let payload = json!({
                "node_id": node_id,
                "revision": document.revision,
                "runtime": document.body,
            });
            emit(format, &payload, || {
                let cache = document.body.cache_budget_bytes.map_or_else(
                    || "the library's".to_string(),
                    |bytes| format!("{bytes} bytes"),
                );
                println!(
                    "node {node_id}: cpu budget {}%, memory budget {}%, cache budget {cache}, graphics card {}, {} (revision {}); applies at its next heartbeat",
                    document.body.cpu_budget_percent,
                    document.body.memory_budget_percent,
                    if document.body.gpu { "on" } else { "off" },
                    if document.body.schedulable {
                        "schedulable"
                    } else {
                        "drained"
                    },
                    document.revision
                );
            })
        }
        NodesCommand::Label {
            node,
            add,
            remove,
            clear,
        } => {
            let node_id = node.unwrap_or_else(|| this_node.clone());
            let current = load_node(store, &node_id).await?;
            let mut labels: Vec<String> = if clear { Vec::new() } else { current.labels };
            labels.retain(|label| !remove.iter().any(|r| r.trim() == label));
            labels.extend(add);
            let updated = set_node_labels(
                store,
                &ConfigActor::Operator { id: "cli".into() },
                &node_id,
                &labels,
            )
            .await?;
            let payload = json!({
                "node_id": updated.node_id,
                "labels": updated.labels,
            });
            emit(format, &payload, || {
                println!(
                    "node {} labels: {}",
                    updated.node_id,
                    if updated.labels.is_empty() {
                        "-".to_string()
                    } else {
                        updated.labels.join(",")
                    }
                );
            })
        }
        NodesCommand::Owner { node, user, clear } => {
            let node_id = node.unwrap_or_else(|| this_node.clone());
            let owner = match (user, clear) {
                (Some(user), false) => Some(resolve_user(store, &user).await?),
                _ => None,
            };
            let updated = set_node_owner(
                store,
                &ConfigActor::Operator { id: "cli".into() },
                &node_id,
                owner.as_ref().map(|user| user.id),
            )
            .await?;
            let payload = json!({
                "node_id": updated.node_id,
                "owner_user_id": updated.owner_user_id,
            });
            // Text output names the user `--user` resolved to.
            emit(format, &payload, || match &owner {
                Some(user) => println!(
                    "node {} is owned by {}",
                    updated.node_id,
                    describe_user(user)
                ),
                None => println!("node {} has no owner", updated.node_id),
            })
        }
        NodesCommand::Invite { user, ttl, label } => {
            let ttl = parse_ttl(&ttl)?;
            let owner = resolve_user(store, &user).await?;
            // A self-signed owner pins its certificate in the link. The daemon
            // writes the pin when it first starts the TLS listener; without it
            // a host cannot verify this owner, so nothing is minted.
            let spki_pin = invite_spki_pin(config)?;
            let minted =
                mint_enrollment_link(store, &cli_enrollment_actor(), owner.id, &label, Some(ttl))
                    .await?;
            let (origin, configured) = invite_origin(config, store).await;
            let url = minted.url(&origin, spki_pin.as_deref());
            let payload = json!({
                "link": link_json(&minted.link, chrono::Utc::now()),
                "url": url.as_str(),
            });
            if !configured {
                eprintln!(
                    "note: integrations.public_origin is not set and no ingress is on; this link \
                     points at {origin}, which only a host on this machine can reach"
                );
            }
            emit(format, &payload, || {
                println!("{}", url.as_str());
                println!(
                    "enrolls one branch node for {}; expires {}; shown once",
                    describe_user(&owner),
                    minted.link.expires_at
                );
            })
        }
        NodesCommand::Invites { command } => match command {
            InvitesCommand::List => {
                let now = chrono::Utc::now();
                let links = list_enrollment_links(store, &cli_enrollment_actor()).await?;
                let rows: Vec<_> = links.iter().map(|link| link_json(link, now)).collect();
                // Text output names each link's user rather than printing user ids.
                let mut owners = BTreeMap::new();
                for link in &links {
                    owners.insert(
                        link.link_id.clone(),
                        owner_label(store, link.for_user_id).await?,
                    );
                }
                emit(format, &json!({ "links": rows }), || {
                    if links.is_empty() {
                        println!("no enrollment links");
                    }
                    for link in &links {
                        println!(
                            "{} {} for {} expires={}{}{}",
                            link.link_id,
                            link.state(now),
                            owners.get(&link.link_id).map_or("-", String::as_str),
                            link.expires_at,
                            link.redeemed_node_id
                                .as_deref()
                                .map(|node| format!(" node={node}"))
                                .unwrap_or_default(),
                            if link.label.is_empty() {
                                String::new()
                            } else {
                                format!(" label={}", link.label)
                            }
                        );
                    }
                })
            }
            InvitesCommand::Revoke { link_id } => {
                let link =
                    revoke_enrollment_link(store, &cli_enrollment_actor(), link_id.trim()).await?;
                let payload = json!({ "link": link_json(&link, chrono::Utc::now()) });
                emit(format, &payload, || {
                    println!("enrollment link {} revoked", link.link_id);
                })
            }
        },
        NodesCommand::Revoke { node } => {
            let credential =
                revoke_node_credential(store, &cli_enrollment_actor(), node.trim()).await?;
            let payload = json!({
                "node_id": credential.node_id,
                "revoked_at": credential.revoked_at,
            });
            emit(format, &payload, || {
                println!(
                    "branch node {} revoked at {}",
                    credential.node_id,
                    credential.revoked_at.as_deref().unwrap_or("-")
                );
            })
        }
    }
}

/// How text output names a node's owner: the display or login name and role.
///
/// # Errors
///
/// Returns an error when the user lookup fails.
async fn owner_label(
    store: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> anyhow::Result<String> {
    Ok(match store.get_user(user_id).await? {
        Some(user) => describe_user(&user),
        None => "a deleted user".into(),
    })
}

/// A user's display or login name and role, as text output shows an owner.
fn describe_user(user: &UserRecord) -> String {
    format!(
        "{} ({})",
        user.display_name
            .as_deref()
            .or(user.login_name.as_deref())
            .unwrap_or("unnamed user"),
        user.role
    )
}

/// The user named by `--user`: a login name, or else a numeric user id. A number that is both one user's login name and another's id
/// is refused rather than guessed.
///
/// # Errors
///
/// Returns an error when no user matches, the match is ambiguous, or the
/// lookup fails.
pub(crate) async fn resolve_user(
    store: &bookclerk_library::LibraryStore,
    user: &str,
) -> anyhow::Result<UserRecord> {
    let user = user.trim();
    let by_login = store.get_user_by_login_name(user).await?;
    let by_id = match user.parse::<i64>() {
        Ok(id) => store.get_user(id).await?,
        Err(_) => None,
    };
    match (by_login, by_id) {
        (Some(login), Some(numbered)) if login.id != numbered.id => anyhow::bail!(
            "`{user}` is the login name of user {} and also user id {}; \
             assign it with PUT /api/config/nodes/{{id}}/owner and an explicit user_id",
            login.id,
            numbered.id
        ),
        (Some(found), _) | (None, Some(found)) => Ok(found),
        (None, None) => anyhow::bail!("no user with login name or id `{user}`"),
    }
}

/// One-line summary of a heartbeat: capacity, budget, committed, measured,
/// availability.
fn status_line(status: &NodeStatus) -> String {
    let cores = |millis: i64| format!("{:.1}", millis as f64 / 1000.0);
    let gib = |bytes: i64| format!("{:.1}G", bytes as f64 / f64::from(1u32 << 30));
    let opt_gib = |bytes: Option<i64>| bytes.map_or_else(|| "?".to_string(), gib);
    format!(
        "cpu {} cores (budget {}, reserved {}, busy {}) | memory {} (budget {}, reserved {}, available {}) | guests {} | availability {:.0}%{}",
        cores(status.cpu_millicores),
        cores(status.cpu_budget_millicores),
        cores(status.reserved.cpu_millicores),
        status
            .cpu_used_millicores
            .map_or_else(|| "?".to_string(), cores),
        opt_gib(status.memory_bytes),
        opt_gib(status.memory_budget_bytes),
        gib(status.reserved.memory_bytes),
        opt_gib(status.memory_available_bytes),
        status.running_guests,
        status.availability_ppm as f64 / 10_000.0,
        if status.schedulable { "" } else { " | drained" }
    )
}

/// How `bookclerk nodes` names a node's relationship to the library:
/// `shared branch`, `remote branch at <origin>` or `local branch`.
///
/// # Arguments
///
/// * `kind` - How the node joined.
/// * `status` - Its latest heartbeat, whose public origin makes a branch
///   remote.
fn relationship_text(kind: NodeKind, status: Option<&NodeStatus>) -> String {
    let origin = status.and_then(|s| s.public_origin.as_deref());
    match (kind, origin) {
        (NodeKind::Shared, _) => "shared branch".to_string(),
        (NodeKind::Branch, Some(origin)) => format!("remote branch at {origin}"),
        (NodeKind::Branch, None) => "local branch".to_string(),
    }
}

/// The lines a node's latest heartbeat adds under it in `bookclerk nodes`:
/// its capacity and use, then its image cache when it keeps one.
///
/// # Arguments
///
/// * `status` - The node's latest heartbeat, if it ever sent one.
/// * `now_ms` - The current time in Unix milliseconds.
fn heartbeat_lines(status: Option<&NodeStatus>, now_ms: i64) -> Vec<String> {
    let Some(status) = status else {
        return vec!["no daemon heartbeat yet".to_string()];
    };
    let mut lines = vec![status_line(status)];
    lines.extend(cache_line(status, now_ms));
    lines.extend(gpu_line(status));
    lines
}

/// The graphics card line of a node, or `None` for a node that found no
/// card it could give a plugin.
///
/// # Arguments
///
/// * `status` - The node's latest heartbeat.
fn gpu_line(status: &NodeStatus) -> Option<String> {
    let model = status.gpu_model.as_deref()?;
    Some(format!(
        "graphics card {model}, {}",
        if status.gpu_offered {
            "offered to plugins"
        } else {
            "kept from plugins"
        }
    ))
}

/// The image caches' line of a node: what they hold of their budget and
/// when they were last swept, or `None` for a node that reports no cache
/// (a Host).
///
/// # Arguments
///
/// * `status` - The node's latest heartbeat.
/// * `now_ms` - The current time in Unix milliseconds.
fn cache_line(status: &NodeStatus, now_ms: i64) -> Option<String> {
    let bytes = status.cache_bytes?;
    let size = |bytes: i64| {
        if bytes >= 1 << 30 {
            format!("{:.1}G", bytes as f64 / f64::from(1u32 << 30))
        } else {
            format!("{:.0}M", bytes as f64 / f64::from(1u32 << 20))
        }
    };
    let budget = status
        .cache_budget_bytes
        .map_or_else(|| "?".to_string(), size);
    let swept = match status.cache_swept_ms {
        Some(at) => {
            let minutes = now_ms.saturating_sub(at).max(0) / 60_000;
            format!("swept {minutes} min ago")
        }
        None => "not swept since start".to_string(),
    };
    Some(format!("cache {} of {budget}, {swept}", size(bytes)))
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{LibraryStore, UserRole};

    use super::{
        cache_line, gpu_line, heartbeat_lines, invite_origin, invite_spki_pin, parse_ttl,
        relationship_text, resolve_user, NodeKind,
    };

    #[test]
    fn the_cache_line_shows_use_budget_and_last_sweep() {
        let mut status = bookclerk_control_plane::NodeStatus {
            node_id: "node-a".into(),
            incarnation: "i".into(),
            started_at: String::new(),
            heartbeat_at: String::new(),
            heartbeat_ms: 0,
            interval_ms: 15_000,
            cpu_millicores: 1000,
            memory_bytes: None,
            cpu_budget_millicores: 1000,
            memory_budget_bytes: None,
            schedulable: true,
            cpu_used_millicores: None,
            memory_available_bytes: None,
            files_dir_free_bytes: None,
            reserved: bookclerk_control_plane::GuestReservation::default(),
            running_guests: 0,
            availability_ppm: 1_000_000,
            online_since_ms: 0,
            cache_bytes: None,
            cache_budget_bytes: None,
            cache_swept_ms: None,
            public_origin: None,
            gpu_model: None,
            gpu_offered: false,
        };
        assert_eq!(cache_line(&status, 0), None, "a branch keeps no cache");
        status.cache_bytes = Some(300 << 20);
        status.cache_budget_bytes = Some(1 << 30);
        assert_eq!(
            cache_line(&status, 0).as_deref(),
            Some("cache 300M of 1.0G, not swept since start")
        );
        status.cache_swept_ms = Some(1_000);
        assert_eq!(
            cache_line(&status, 1_000 + 12 * 60_000).as_deref(),
            Some("cache 300M of 1.0G, swept 12 min ago")
        );

        // The node list prints it under the node's status line.
        let lines = heartbeat_lines(Some(&status), 1_000 + 12 * 60_000);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("cpu 1.0 cores"), "{lines:?}");
        assert_eq!(lines[1], "cache 300M of 1.0G, swept 12 min ago");
        status.cache_bytes = None;
        assert_eq!(heartbeat_lines(Some(&status), 0).len(), 1);
        assert_eq!(heartbeat_lines(None, 0), ["no daemon heartbeat yet"]);

        // A node that found a graphics card says whether plugins get it.
        assert_eq!(gpu_line(&status), None);
        status.gpu_model = Some("NVIDIA GeForce RTX 4060".into());
        assert_eq!(
            gpu_line(&status).as_deref(),
            Some("graphics card NVIDIA GeForce RTX 4060, kept from plugins")
        );
        status.gpu_offered = true;
        assert_eq!(
            heartbeat_lines(Some(&status), 0).last().map(String::as_str),
            Some("graphics card NVIDIA GeForce RTX 4060, offered to plugins")
        );
        status.gpu_model = None;
        status.gpu_offered = false;

        // A branch is local until its heartbeat reports an address.
        assert_eq!(
            relationship_text(NodeKind::Branch, Some(&status)),
            "local branch"
        );
        assert_eq!(relationship_text(NodeKind::Branch, None), "local branch");
        status.public_origin = Some("https://branch.example".into());
        assert_eq!(
            relationship_text(NodeKind::Branch, Some(&status)),
            "remote branch at https://branch.example"
        );
        assert_eq!(
            relationship_text(NodeKind::Shared, Some(&status)),
            "shared branch"
        );
    }

    #[test]
    fn ttl_parses_units_and_refuses_others() {
        assert_eq!(parse_ttl("24h").unwrap().as_secs(), 86_400);
        assert_eq!(parse_ttl("30m").unwrap().as_secs(), 1_800);
        assert_eq!(parse_ttl("7d").unwrap().as_secs(), 604_800);
        assert_eq!(parse_ttl("90s").unwrap().as_secs(), 90);
        assert!(parse_ttl("24").is_err());
        assert!(parse_ttl("h").is_err());
        assert!(parse_ttl("1w").is_err());
    }

    #[test]
    fn self_signed_invites_need_the_pin() {
        let files = tempfile::tempdir().unwrap();
        let config_path = files.path().join("config.toml");
        std::fs::write(
            &config_path,
            "[integrations]\npublic_origin = \"https://owner.example:8443\"\n\n[daemon.node_api]\nmode = \"self_signed\"\ntls_listen = \"127.0.0.1:0\"\n",
        )
        .unwrap();
        let load = || {
            bookclerk_config::Config::load(
                Some(files.path().to_path_buf()),
                Some(config_path.clone()),
            )
            .unwrap()
        };
        let err = invite_spki_pin(&load()).unwrap_err().to_string();
        assert!(err.contains("start bookclerkd once"), "{err}");

        let dir = files
            .path()
            .join(bookclerk_config::NODE_API_SELF_SIGNED_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let pin = "A".repeat(43);
        std::fs::write(dir.join(bookclerk_config::NODE_API_SPKI_PIN_FILE), &pin).unwrap();
        assert_eq!(invite_spki_pin(&load()).unwrap(), Some(pin));

        // Other modes carry no pin and need none.
        std::fs::write(&config_path, "").unwrap();
        assert_eq!(invite_spki_pin(&load()).unwrap(), None);
    }

    #[tokio::test]
    async fn invites_without_an_origin_name_the_loopback_binds_port() {
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        let mut config = bookclerk_config::Config::default();
        config.daemon.listen = "192.168.1.5:9000,127.0.0.1:8787".into();
        assert_eq!(
            invite_origin(&config, &store).await,
            ("http://localhost:8787".to_string(), false)
        );
    }

    #[tokio::test]
    async fn resolve_user_reads_logins_before_ids_and_refuses_ambiguous_numbers() {
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        let riley = store
            .create_user_with_login(UserRole::Member, Some("Riley"), Some("riley"), None)
            .await
            .unwrap();
        // A numeric login whose number is not also a user id.
        let numeric = store
            .create_user_with_login(UserRole::Member, Some("Numeric"), Some("4242"), None)
            .await
            .unwrap();

        assert_eq!(resolve_user(&store, "riley").await.unwrap().id, riley.id);
        assert_eq!(
            resolve_user(&store, &riley.id.to_string())
                .await
                .unwrap()
                .id,
            riley.id
        );
        assert_eq!(resolve_user(&store, "4242").await.unwrap().id, numeric.id);
        assert!(resolve_user(&store, "nobody").await.is_err());
        assert!(resolve_user(&store, "999999").await.is_err());

        // A login that is another user's id is ambiguous.
        let shadow = store
            .create_user_with_login(
                UserRole::Member,
                Some("Shadow"),
                Some(&riley.id.to_string()),
                None,
            )
            .await
            .unwrap();
        assert_ne!(shadow.id, riley.id);
        let err = resolve_user(&store, &riley.id.to_string())
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("also user id"), "{err}");
    }
}
