//! `bookclerk observability`: the library's observability settings, the
//! same `core.observability` document the web API and Settings edit.
//!
//! `get` and `set` read and write the library database directly, like
//! `nodes`; every node applies a change at its next settings refresh.
//! `query` and `trace` ask the running daemon, whose local observability
//! store answers, together with the recent records the other nodes' stores
//! still hold in memory; a node that did not answer in time is printed as
//! partial. The CLI itself sends no telemetry: its commands run in
//! the daemon, which sends their work.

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
    /// Run one read-only SQL query over the local observability store's
    /// `logs`, `spans` and `metrics` tables (asks the running daemon).
    Query {
        /// The query, such as `SELECT time, level, body FROM logs ORDER BY
        /// time DESC`.
        sql: String,
        /// RFC 3339 time of the oldest record to read (default: an hour ago).
        #[arg(long)]
        start: Option<String>,
        /// RFC 3339 time to read up to, exclusive (default: no limit).
        #[arg(long)]
        end: Option<String>,
        /// Most rows to print, 1 to 10000 (default 1000).
        #[arg(long)]
        max_rows: Option<u32>,
        /// The store's destination name, when more than one runs.
        #[arg(long)]
        store: Option<String>,
    },
    /// Print one trace's spans and the log records written inside it.
    Trace {
        /// The trace id: 32 hex digits.
        trace_id: String,
        /// RFC 3339 time of the oldest record to read (default: a day ago).
        #[arg(long)]
        start: Option<String>,
        /// RFC 3339 time to read up to, exclusive (default: no limit).
        #[arg(long)]
        end: Option<String>,
        /// The store's destination name, when more than one runs.
        #[arg(long)]
        store: Option<String>,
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
    let command = match command {
        ObservabilityCommand::Query {
            sql,
            start,
            end,
            max_rows,
            store,
        } => {
            let body = json!({
                "sql": sql,
                "start": start,
                "end": end,
                "max_rows": max_rows,
                "store": store,
            });
            let answer = daemon_call(config, "/api/observability/query", Some(body)).await?;
            return emit(format, &answer, || {
                print_rows(&answer);
                print_partial(&answer);
            });
        }
        ObservabilityCommand::Trace {
            trace_id,
            start,
            end,
            store,
        } => {
            let mut query = Vec::new();
            for (key, value) in [("start", start), ("end", end), ("store", store)] {
                if let Some(value) = value {
                    query.push(format!(
                        "{key}={}",
                        crate::commands::events::encode_path_segment(&value)
                    ));
                }
            }
            let mut path = format!(
                "/api/observability/traces/{}",
                crate::commands::events::encode_path_segment(&trace_id)
            );
            if !query.is_empty() {
                path = format!("{path}?{}", query.join("&"));
            }
            let answer = daemon_call(config, &path, None).await?;
            return emit(format, &answer, || {
                println!("spans:");
                print_rows(&answer["spans"]);
                println!("logs:");
                print_rows(&answer["logs"]);
                print_partial(&answer);
            });
        }
        other => other,
    };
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
        // Answered by the daemon above.
        ObservabilityCommand::Query { .. } | ObservabilityCommand::Trace { .. } => Ok(()),
    }
}

/// Sends one request to the running daemon with the operator token: a
/// JSON POST when `body` is set, a GET otherwise.
async fn daemon_call(
    config: &Config,
    path: &str,
    body: Option<serde_json::Value>,
) -> anyhow::Result<serde_json::Value> {
    let token = crate::commands::daemon_cmd::operator_bearer(config).await?;
    let base = crate::commands::daemon_cmd::daemon_base_url(config, token.as_deref())?;
    let url = format!("{base}{path}");
    bookclerk_config::task::spawn_blocking(move || match body {
        Some(body) => crate::commands::upload::post_json(&url, token.as_deref(), &body),
        None => crate::commands::upload::get_json(&url, token.as_deref()),
    })
    .await
    .map_err(|err| anyhow::anyhow!("daemon call: {err}"))?
}

/// Prints an answer's rows as tab-separated lines under a header, then a
/// note when rows were left out.
fn print_rows(answer: &serde_json::Value) {
    let columns: Vec<&str> = answer["columns"]
        .as_array()
        .map(|columns| {
            columns
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect()
        })
        .unwrap_or_default();
    println!("{}", columns.join("\t"));
    for row in answer["rows"].as_array().into_iter().flatten() {
        let cells: Vec<String> = row
            .as_array()
            .into_iter()
            .flatten()
            .map(|cell| match cell {
                serde_json::Value::String(text) => text.replace(['\t', '\n'], " "),
                serde_json::Value::Null => "NULL".to_string(),
                other => other.to_string(),
            })
            .collect();
        println!("{}", cells.join("\t"));
    }
    if answer["truncated"].as_bool() == Some(true) {
        println!("(more rows matched; raise --max-rows or narrow the query)");
    }
}

/// Prints a note for each node whose recent records the answer lacks,
/// because its store missed the deadline or failed.
fn print_partial(answer: &serde_json::Value) {
    for node in answer["partial"].as_array().into_iter().flatten() {
        let reason = node["reason"].as_str().unwrap_or("unknown");
        match node["node"].as_str().unwrap_or("?") {
            // The other replicas could not be listed, so none was asked.
            "*" => println!("(partial: recent records from other nodes may be missing: {reason})"),
            name => println!("(partial: recent records from node {name} may be missing: {reason})"),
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
    use crate::commands::daemon_cmd::test_daemon;

    #[tokio::test]
    async fn query_posts_the_sql_to_the_daemon() {
        let (addr, server) = test_daemon::serve_once(
            r#"{"store":"store","columns":["n"],"rows":[[1]],"truncated":true}"#,
        );
        run(
            ObservabilityCommand::Query {
                sql: "SELECT count(*) AS n FROM logs".into(),
                start: None,
                end: None,
                max_rows: Some(5),
                store: None,
            },
            &test_daemon::config_for(addr),
            OutputFormat::Text,
        )
        .await
        .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("POST /api/observability/query "),
            "{request}"
        );
        assert!(
            request.contains("content-type: application/json"),
            "{request}"
        );
    }

    #[tokio::test]
    async fn trace_reads_spans_and_logs() {
        let (addr, server) = test_daemon::serve_once(
            r#"{"store":"store","spans":{"columns":["name"],"rows":[["scan"]],"truncated":false},
               "logs":{"columns":["body"],"rows":[[null]],"truncated":false}}"#,
        );
        run(
            ObservabilityCommand::Trace {
                trace_id: "ab".repeat(16),
                start: Some("2026-12-09T09:00:00+01:00".into()),
                end: None,
                store: Some("store".into()),
            },
            &test_daemon::config_for(addr),
            OutputFormat::Text,
        )
        .await
        .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with(&format!(
                "GET /api/observability/traces/{}?start=2026-12-09T09%3A00%3A00%2B01%3A00&store=store ",
                "ab".repeat(16)
            )),
            "{request}"
        );
    }

    #[test]
    fn rows_print_as_tab_separated_lines() {
        print_rows(&json!({
            "columns": ["a", "b"],
            "rows": [["x\ty", null], [1, true]],
            "truncated": true
        }));
        print_partial(&json!({
            "partial": [
                {"node": "node-b", "reason": "did not answer within 8 s"},
                {"node": "*", "reason": "the other replicas could not be listed"}
            ]
        }));
    }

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
