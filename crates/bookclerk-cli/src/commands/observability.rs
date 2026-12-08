//! `bookclerk observability`: the library's observability settings, the
//! same `core.observability` document the web API and Settings edit.
//!
//! Reads and writes the library database directly, like `nodes`; every node
//! applies a change at its next settings refresh. The CLI itself sends no
//! telemetry: its commands run in the daemon, which sends their work.

use bookclerk_config::Config;
use bookclerk_library::control_plane::{
    list_all_plugin_instances, load_observability_settings, replace_observability_settings,
    ConfigActor, ObservabilityReplace,
};
use bookclerk_observability::settings::{
    check_destinations, destination_name, ObservabilitySettingsV1,
};
use clap::Subcommand;
use serde_json::json;

use crate::format_out::{emit, OutputFormat};

#[derive(Debug, Subcommand)]
/// `bookclerk observability` verbs.
pub enum ObservabilityCommand {
    /// Print the settings document, or one key of it.
    Get {
        /// Dotted key (`traces.head_sampling_rate`); the whole document
        /// when absent.
        key: Option<String>,
    },
    /// Change one key. Lists are comma-separated; an empty value clears a
    /// list or an optional value. A metrics destination is `name` or
    /// `name:delta`.
    Set {
        /// Dotted key (`logs.destinations`, `destinations.grafana.redaction`).
        key: String,
        /// New value.
        value: String,
    },
}

/// Runs one `bookclerk observability` verb.
///
/// # Errors
///
/// Returns an error when the library cannot be opened, a key or value is
/// invalid, a destination name fits no installed destination, or another
/// write landed first.
pub async fn run(
    command: ObservabilityCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let store = crate::registry::open_library(config).await?;
    let stored = load_observability_settings(&store).await?;
    let (revision, mut settings) = stored
        .map(|doc| (doc.revision, doc.body))
        .unwrap_or_else(|| (0, ObservabilitySettingsV1::default()));
    match command {
        ObservabilityCommand::Get { key } => {
            let document = serde_json::to_value(&settings)?;
            let value = match &key {
                None => document,
                Some(key) => lookup(&document, key)
                    .ok_or_else(|| anyhow::anyhow!("`{key}` is not set in the document"))?,
            };
            let payload = json!({ "key": key, "value": value, "revision": revision });
            emit(format, &payload, || {
                match &value {
                    serde_json::Value::String(text) => println!("{text}"),
                    other => println!(
                        "{}",
                        serde_json::to_string_pretty(other).unwrap_or_default()
                    ),
                }
                println!("revision={revision}");
            })
        }
        ObservabilityCommand::Set { key, value } => {
            settings.set_key(&key, &value)?;
            settings.validate()?;
            check_destinations(&settings, &installed_destinations(config, &store).await?)?;
            let outcome = replace_observability_settings(
                &store,
                &ConfigActor::Operator { id: "cli".into() },
                revision,
                &settings,
                &operation_id(),
            )
            .await?;
            let revision = match outcome {
                ObservabilityReplace::Applied(doc) => doc.revision,
                ObservabilityReplace::Replayed { revision } => revision,
                ObservabilityReplace::Conflict { current_revision } => anyhow::bail!(
                    "revision conflict: the settings changed meanwhile (revision {current_revision}); run the command again"
                ),
            };
            let payload = json!({ "key": key, "value": value, "revision": revision });
            emit(format, &payload, || {
                println!("set {key}={value}");
                println!("revision={revision}");
            })
        }
    }
}

/// A unique id for one CLI write.
fn operation_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("cli-observability-{}-{nanos}", std::process::id())
}

/// The value at a dotted key of the document's JSON.
fn lookup(document: &serde_json::Value, key: &str) -> Option<serde_json::Value> {
    let mut value = document;
    let mut rest = key;
    // Destination names may hold dots, so `destinations.<name>.<option>`
    // splits on the last dot only.
    if let Some(tail) = rest.strip_prefix("destinations.") {
        value = value.get("destinations")?;
        return match tail.rsplit_once('.') {
            Some((name, option)) if value.get(tail).is_none() => {
                value.get(name)?.get(option).cloned()
            }
            _ => value.get(tail).cloned(),
        };
    }
    while let Some((head, tail)) = rest.split_once('.') {
        value = value.get(head)?;
        rest = tail;
    }
    value.get(rest).cloned()
}

/// Each installed observability destination instance's `[observability]`
/// table, by destination name, with the names several instances share.
async fn installed_destinations(
    config: &Config,
    store: &bookclerk_library::LibraryStore,
) -> anyhow::Result<
    bookclerk_observability::DestinationsByName<bookclerk_observability::ObservabilityManifest>,
> {
    let plugins = bookclerk_plugin_host::discover_plugins(config)?;
    let instances = list_all_plugin_instances(store).await?;
    Ok(instances
        .iter()
        .filter_map(|instance| {
            let plugin = plugins
                .iter()
                .find(|p| p.plugin_key().canonical() == instance.plugin_key)?;
            let table = plugin.manifest.observability.clone()?;
            Some((
                destination_name(&instance.display_name, &plugin.manifest.id),
                table,
            ))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotted_keys_read_nested_values() {
        let document = json!({
            "traces": {"head_sampling_rate": 0.1},
            "destinations": {"grafana.cloud": {"redaction": "reports"}}
        });
        assert_eq!(
            lookup(&document, "traces.head_sampling_rate"),
            Some(json!(0.1))
        );
        assert_eq!(
            lookup(&document, "destinations.grafana.cloud.redaction"),
            Some(json!("reports"))
        );
        assert_eq!(lookup(&document, "logs.level"), None);
    }
}
