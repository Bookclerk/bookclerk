//! Runs one read-only SQL query over the store's tables with DataFusion.
//!
//! [`referenced_tables`] reads which of `logs`, `spans`, `metrics` and
//! `data_points` the query names, so the store loads only those; any other
//! bare name that is a dataset name reads that dataset's rows of
//! `data_points`, as Workers Analytics Engine's SQL reads a dataset by its
//! name. [`run`] registers the loaded rows, and a view per dataset named,
//! and runs the query with DDL, DML and statements refused, a memory cap
//! and a row limit, then writes the answer as the JSON array of arrays the
//! ABI's `ObservabilityRows` carries.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bookclerk_plugin_sdk::{
    ObservabilityRows, PluginError, MAX_OBSERVABILITY_QUERY_COLUMNS,
    MAX_OBSERVABILITY_QUERY_COLUMN_BYTES, MAX_OBSERVABILITY_QUERY_REPLY_BYTES,
};
use datafusion::arrow::array::{Array, ArrayRef, AsArray};
use datafusion::arrow::datatypes::{
    DataType, Float16Type, Float32Type, Float64Type, Int16Type, Int32Type, Int64Type, Int8Type,
    UInt16Type, UInt32Type, UInt64Type, UInt8Type,
};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::datasource::MemTable;
use datafusion::execution::context::SQLOptions;
use datafusion::execution::runtime_env::RuntimeEnvBuilder;
use datafusion::prelude::{SessionConfig, SessionContext};

use crate::schema::Table;

/// Memory a query's operators may hold under [`run`]: half the default
/// `query_memory_mib`.
pub const DEFAULT_OPERATOR_BYTES: usize = 128 * 1024 * 1024;

/// Room left in the reply for the closing bracket.
const REPLY_SLACK: usize = 16;

/// A session that refuses anything but reads, with the memory cap and
/// the store's own functions.
///
/// # Arguments
///
/// * `operator_bytes` - Most memory the query's operators (sorts, joins,
///   aggregates) may hold.
fn session(operator_bytes: usize) -> Result<SessionContext, PluginError> {
    let config = SessionConfig::new()
        .with_target_partitions(1)
        .with_information_schema(false);
    let runtime = RuntimeEnvBuilder::new()
        .with_memory_limit(operator_bytes, 1.0)
        .build_arc()
        .map_err(|err| PluginError::internal(format!("query engine: {err}")))?;
    let ctx = SessionContext::new_with_config_rt(config, runtime);
    ctx.register_udf(crate::functions::Attribute::udf());
    Ok(ctx)
}

/// The options every query runs under: no DDL, no DML, no `SET`.
fn read_only() -> SQLOptions {
    SQLOptions::new()
        .with_allow_ddl(false)
        .with_allow_dml(false)
        .with_allow_statements(false)
}

/// Whether `name` can be a dataset's name (`[a-z][a-z0-9_]{0,62}`), so a
/// query may read the dataset by it.
fn is_dataset_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 63
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// What `sql` reads: the store's tables, and the datasets it names by
/// their own names (each of which reads `data_points`).
///
/// # Errors
///
/// `invalid_params` when the SQL does not parse, is more than one
/// statement, or names a table that is neither one the store keeps nor a
/// dataset name.
fn references(sql: &str) -> Result<(BTreeSet<Table>, BTreeSet<String>), PluginError> {
    // Only parses: no operator runs.
    let ctx = session(0)?;
    let state = ctx.state();
    let dialect = state.config().options().sql_parser.dialect;
    let statement = state
        .sql_to_statement(sql, &dialect)
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    let references = state
        .resolve_table_references(&statement)
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    let mut tables = BTreeSet::new();
    let mut datasets = BTreeSet::new();
    for reference in references {
        let name = match &reference {
            TableReference::Bare { table } => Some(table.as_ref()),
            TableReference::Partial { .. } | TableReference::Full { .. } => None,
        };
        if let Some(table) = name.and_then(Table::from_name) {
            tables.insert(table);
        } else if let Some(dataset) = name.filter(|name| is_dataset_name(name)) {
            tables.insert(Table::DataPoints);
            datasets.insert(dataset.to_string());
        } else {
            return Err(PluginError::invalid_params(format!(
                "no table `{reference}`; the store keeps logs, spans, metrics and \
                 data_points, and each dataset by its own name"
            )));
        }
    }
    Ok((tables, datasets))
}

/// Which of the store's tables `sql` reads; a dataset named by its own
/// name reads `data_points`.
///
/// # Errors
///
/// `invalid_params` when the SQL does not parse, is more than one
/// statement, or names a table that is neither one the store keeps nor a
/// dataset name.
pub fn referenced_tables(sql: &str) -> Result<BTreeSet<Table>, PluginError> {
    references(sql).map(|(tables, _)| tables)
}

/// Runs `sql` over `tables` and answers at most `max_rows` rows.
///
/// # Arguments
///
/// * `sql` - One read-only query.
/// * `tables` - The rows of every table the query reads.
/// * `max_rows` - Most rows to answer; more set `truncated`.
///
/// # Returns
///
/// The answer's columns and rows, `truncated` when rows were left out.
///
/// # Errors
///
/// `invalid_params` when the query does not plan or run (an unknown
/// column, a write, a type error) or answers too many columns.
pub async fn run(
    sql: &str,
    tables: BTreeMap<Table, Vec<RecordBatch>>,
    max_rows: usize,
) -> Result<ObservabilityRows, PluginError> {
    run_within(sql, tables, max_rows, DEFAULT_OPERATOR_BYTES).await
}

/// [`run`] with its operators (sorts, joins, aggregates) held to at most
/// `operator_bytes` of memory: the store passes half its
/// `query_memory_mib` setting.
///
/// # Errors
///
/// As [`run`]; a query whose operators need more memory is refused.
pub async fn run_within(
    sql: &str,
    tables: BTreeMap<Table, Vec<RecordBatch>>,
    max_rows: usize,
    operator_bytes: usize,
) -> Result<ObservabilityRows, PluginError> {
    let ctx = session(operator_bytes)?;
    for table in Table::ALL {
        let batches = tables.get(&table).cloned().unwrap_or_default();
        let provider = MemTable::try_new(table.schema(), vec![batches])
            .map_err(|err| PluginError::internal(err.to_string()))?;
        ctx.register_table(table.name(), Arc::new(provider))
            .map_err(|err| PluginError::internal(err.to_string()))?;
    }
    // Each dataset the query names is a view of its rows; the name was
    // checked against the dataset pattern, so it is safe to quote here.
    let (_, datasets) = references(sql)?;
    for dataset in datasets {
        let view = ctx
            .sql(&format!(
                "SELECT * FROM data_points WHERE dataset = '{dataset}'"
            ))
            .await
            .map_err(|err| PluginError::internal(err.to_string()))?
            .into_view();
        ctx.register_table(dataset.as_str(), view)
            .map_err(|err| PluginError::internal(err.to_string()))?;
    }
    let frame = ctx
        .sql_with_options(sql, read_only())
        .await
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    let frame = frame
        .limit(0, Some(max_rows.saturating_add(1)))
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    let schema = frame.schema().as_arrow().clone();
    let batches = frame
        .collect()
        .await
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    let column_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_COLUMNS).unwrap_or(usize::MAX);
    if schema.fields().is_empty() || schema.fields().len() > column_cap {
        return Err(PluginError::invalid_params(format!(
            "a query answers 1 to {column_cap} columns"
        )));
    }
    let columns = schema
        .fields()
        .iter()
        .map(|field| column_name(field.name()))
        .collect();
    let byte_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_REPLY_BYTES).unwrap_or(usize::MAX);
    let (rows, truncated) = rows_json(&batches, max_rows, byte_cap)?;
    Ok(ObservabilityRows {
        columns,
        rows,
        truncated,
        omitted_keys: Vec::new(),
    })
}

/// A column name the host accepts: no control characters, not empty, at
/// most [`MAX_OBSERVABILITY_QUERY_COLUMN_BYTES`] bytes.
fn column_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = if c.is_control() { '\u{fffd}' } else { c };
        if out.len() + c.len_utf8() > MAX_OBSERVABILITY_QUERY_COLUMN_BYTES {
            break;
        }
        out.push(c);
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

/// Writes up to `max_rows` rows as a JSON array of arrays of at most
/// `byte_cap` bytes; the flag says whether rows were left out.
fn rows_json(
    batches: &[RecordBatch],
    max_rows: usize,
    byte_cap: usize,
) -> Result<(Vec<u8>, bool), PluginError> {
    let mut out = Vec::from(&b"["[..]);
    let mut written = 0usize;
    let options = FormatOptions::default().with_null("null");
    let mut row_bytes = Vec::new();
    for batch in batches {
        let formatters = batch
            .columns()
            .iter()
            .map(|column| ArrayFormatter::try_new(column.as_ref(), &options))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| PluginError::internal(err.to_string()))?;
        for row in 0..batch.num_rows() {
            if written == max_rows {
                return Ok((close(out), true));
            }
            row_bytes.clear();
            row_bytes.push(b'[');
            for (i, column) in batch.columns().iter().enumerate() {
                if i > 0 {
                    row_bytes.push(b',');
                }
                write_cell(&mut row_bytes, column, &formatters[i], row)?;
            }
            row_bytes.push(b']');
            let separator = usize::from(written > 0);
            if out.len() + separator + row_bytes.len() + REPLY_SLACK > byte_cap {
                return Ok((close(out), true));
            }
            if separator == 1 {
                out.push(b',');
            }
            out.extend_from_slice(&row_bytes);
            written += 1;
        }
    }
    Ok((close(out), false))
}

/// Closes the outer array.
fn close(mut out: Vec<u8>) -> Vec<u8> {
    out.push(b']');
    out
}

/// Writes one cell as a JSON value: numbers and booleans as themselves,
/// non-finite floats and everything else (timestamps, lists, structs) as
/// the text Arrow formats them to.
fn write_cell(
    out: &mut Vec<u8>,
    column: &ArrayRef,
    formatter: &ArrayFormatter<'_>,
    row: usize,
) -> Result<(), PluginError> {
    if column.is_null(row) {
        out.extend_from_slice(b"null");
        return Ok(());
    }
    let number = match column.data_type() {
        DataType::Boolean => {
            let value = column.as_boolean().value(row);
            out.extend_from_slice(if value { b"true" } else { b"false" });
            return Ok(());
        }
        DataType::Int8 => Some(serde_json::Value::from(
            column.as_primitive::<Int8Type>().value(row),
        )),
        DataType::Int16 => Some(serde_json::Value::from(
            column.as_primitive::<Int16Type>().value(row),
        )),
        DataType::Int32 => Some(serde_json::Value::from(
            column.as_primitive::<Int32Type>().value(row),
        )),
        DataType::Int64 => Some(serde_json::Value::from(
            column.as_primitive::<Int64Type>().value(row),
        )),
        DataType::UInt8 => Some(serde_json::Value::from(
            column.as_primitive::<UInt8Type>().value(row),
        )),
        DataType::UInt16 => Some(serde_json::Value::from(
            column.as_primitive::<UInt16Type>().value(row),
        )),
        DataType::UInt32 => Some(serde_json::Value::from(
            column.as_primitive::<UInt32Type>().value(row),
        )),
        DataType::UInt64 => Some(serde_json::Value::from(
            column.as_primitive::<UInt64Type>().value(row),
        )),
        DataType::Float16 => float(f64::from(column.as_primitive::<Float16Type>().value(row))),
        DataType::Float32 => float(f64::from(column.as_primitive::<Float32Type>().value(row))),
        DataType::Float64 => float(column.as_primitive::<Float64Type>().value(row)),
        _ => None,
    };
    let value = match number {
        Some(value) => value,
        None => serde_json::Value::String(formatter.value(row).to_string()),
    };
    serde_json::to_writer(out, &value).map_err(|err| PluginError::internal(err.to_string()))
}

/// A finite float as a JSON number; `None` for NaN and infinities, which
/// are written as text.
fn float(value: f64) -> Option<serde_json::Value> {
    serde_json::Number::from_f64(value).map(serde_json::Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{decode, tests::logs_request, tests::metrics_request};
    use bookclerk_plugin_abi::observability::{checked_query_rows, QueryCell};

    /// The logs table with rows at `times`.
    fn logs(times: &[u64]) -> BTreeMap<Table, Vec<RecordBatch>> {
        let records: Vec<(u64, &str)> = times.iter().map(|t| (*t, "hello")).collect();
        let batch = decode(Table::Logs, &logs_request(&records)).expect("decode");
        BTreeMap::from([(Table::Logs, vec![batch])])
    }

    #[test]
    fn references_name_only_store_tables() {
        let tables = referenced_tables(
            "WITH recent AS (SELECT * FROM logs) SELECT * FROM recent JOIN spans USING (trace_id)",
        )
        .expect("tables");
        assert_eq!(tables, BTreeSet::from([Table::Logs, Table::Spans]));
        // A bare dataset name reads that dataset's rows of `data_points`.
        assert_eq!(
            referenced_tables("SELECT * FROM downloads").expect("dataset"),
            BTreeSet::from([Table::DataPoints])
        );
        assert!(referenced_tables(r#"SELECT * FROM "Users""#).is_err());
        assert!(referenced_tables(r#"SELECT * FROM "1st""#).is_err());
        assert!(referenced_tables("SELECT * FROM other.logs").is_err());
        assert!(referenced_tables("SELECT 1; SELECT 2").is_err());
        assert!(referenced_tables("SELEC").is_err());
        assert_eq!(
            referenced_tables("SELECT 1").expect("none"),
            BTreeSet::new()
        );
    }

    #[tokio::test]
    async fn a_dataset_is_read_by_its_own_name() {
        let points = decode(
            Table::DataPoints,
            &crate::decode::tests::data_points_request(&[
                (1, "libro", 100.0, 1),
                (2, "libro", 50.0, 4),
                (3, "chirp", 10.0, 2),
            ]),
        )
        .expect("decode");
        let sql = "SELECT blob1, SUM(_sample_interval * double1) AS bytes, \
                   SUM(_sample_interval) AS downloads FROM downloads \
                   GROUP BY blob1 ORDER BY blob1";
        let tables = referenced_tables(sql).expect("tables");
        let loaded = tables
            .iter()
            .map(|table| (*table, vec![points.clone()]))
            .collect();
        let rows = run(sql, loaded, 10).await.expect("rows");
        assert_eq!(rows.columns, ["blob1", "bytes", "downloads"]);
        assert_eq!(
            String::from_utf8(rows.rows).expect("utf-8"),
            r#"[["chirp",20.0,2],["libro",300.0,5]]"#
        );
        // The weighted mean and the dataset filter the web app's Query
        // Builder writes (`ui/src/lib/observability.ts`): a point without
        // the number does not weigh on it.
        let mean = run(
            "SELECT blob1, sum(double1 * _sample_interval) / \
             sum(CASE WHEN double1 IS NOT NULL THEN _sample_interval END) AS value, \
             sum(double2 * _sample_interval) / \
             sum(CASE WHEN double2 IS NOT NULL THEN _sample_interval END) AS missing \
             FROM data_points WHERE dataset = 'downloads' GROUP BY blob1 ORDER BY blob1",
            BTreeMap::from([(Table::DataPoints, vec![points.clone()])]),
            10,
        )
        .await
        .expect("mean");
        assert_eq!(
            String::from_utf8(mean.rows).expect("utf-8"),
            r#"[["chirp",10.0,null],["libro",60.0,null]]"#
        );
        // Another dataset's name reads none of these rows.
        let other = run(
            "SELECT COUNT(*) FROM errors",
            BTreeMap::from([(Table::DataPoints, vec![points])]),
            10,
        )
        .await
        .expect("rows");
        assert_eq!(String::from_utf8(other.rows).expect("utf-8"), "[[0]]");
    }

    #[tokio::test]
    async fn a_query_answers_rows_the_host_accepts() {
        let rows = run(
            "SELECT time, body, severity_number, plugin FROM logs ORDER BY time",
            logs(&[2, 1]),
            10,
        )
        .await
        .expect("run");
        assert_eq!(rows.columns, ["time", "body", "severity_number", "plugin"]);
        assert!(!rows.truncated);
        let checked = checked_query_rows(&rows, 10).expect("accepted");
        assert_eq!(checked.rows.len(), 2);
        assert_eq!(
            checked.rows[0][0],
            QueryCell::Text("1970-01-01T00:00:00.000000001Z".into())
        );
        assert_eq!(checked.rows[0][1], QueryCell::Text("hello".into()));
        assert_eq!(checked.rows[0][2], QueryCell::Number(9.into()));
    }

    /// The plugin filter the web app's Query Builder writes
    /// (`ui/src/lib/observability.ts`): a key is found by how it ends.
    #[tokio::test]
    async fn a_plugin_is_found_by_the_name_its_key_ends_in() {
        for (key, found) in [
            ("echo", 1),
            ("path:file:///opt/plugins/Echo", 1),
            ("npm:https://registry.npmjs.org/#echo", 1),
            ("npm:https://registry.npmjs.org/#@me/echo", 0),
            ("path:file:///opt/echo/chirp", 0),
            ("path:file:///opt/plugins/not-echo", 0),
        ] {
            let sql = format!(
                "WITH named AS (SELECT '{key}' AS plugin FROM logs) \
                 SELECT count(*) FROM named WHERE (plugin IN ('Echo', 'echo') \
                 OR ends_with(lower(plugin), '#echo') \
                 OR (strpos(plugin, '#') = 0 AND (ends_with(lower(plugin), '/echo'))))"
            );
            let rows = run(&sql, logs(&[1]), 10).await.expect("run");
            assert_eq!(
                String::from_utf8(rows.rows).expect("utf-8"),
                format!("[[{found}]]"),
                "{key}"
            );
        }
    }

    #[tokio::test]
    async fn rows_past_the_limit_are_left_out() {
        let rows = run("SELECT time FROM logs", logs(&[1, 2, 3]), 2)
            .await
            .expect("run");
        assert!(rows.truncated);
        assert_eq!(checked_query_rows(&rows, 2).expect("ok").rows.len(), 2);
    }

    #[tokio::test]
    async fn writes_and_settings_are_refused() {
        for sql in [
            "CREATE TABLE t (a INT)",
            "INSERT INTO logs (body) VALUES ('x')",
            "SET datafusion.execution.batch_size = 1",
            "DROP TABLE logs",
        ] {
            let err = run(sql, logs(&[1]), 10).await.expect_err(sql);
            assert_eq!(
                err.code,
                bookclerk_plugin_sdk::PluginErrorCode::InvalidParams,
                "{sql}"
            );
        }
    }

    #[tokio::test]
    async fn empty_tables_and_aggregates_work() {
        let rows = run("SELECT count(*) AS n FROM spans", BTreeMap::new(), 10)
            .await
            .expect("run");
        assert_eq!(rows.rows, b"[[0]]");
        let metrics = decode(Table::Metrics, &metrics_request(100)).expect("decode");
        let rows = run(
            "SELECT kind, value, monotonic, CAST('NaN' AS DOUBLE) AS nan, \
             arrow_cast(1, 'Int8') AS small FROM metrics WHERE name = 'requests'",
            BTreeMap::from([(Table::Metrics, vec![metrics])]),
            10,
        )
        .await
        .expect("run");
        assert_eq!(
            String::from_utf8(rows.rows).expect("utf8"),
            r#"[["sum",7.0,true,"NaN",1]]"#
        );
    }

    #[tokio::test]
    async fn attributes_read_by_key() {
        let rows = run(
            "SELECT attribute(attributes, 'job') AS job, attribute(attributes, 'none') AS none, \
             attribute('{\"a\":1}', 'a') AS literal FROM logs",
            logs(&[1]),
            10,
        )
        .await
        .expect("run");
        assert_eq!(
            String::from_utf8(rows.rows).expect("utf8"),
            r#"[["scan",null,"1"]]"#
        );
    }

    /// The built-in metrics as the host sends them: cumulative, from a
    /// process that started at 30 s, with `total` of everything at `time`.
    fn builtin_metrics(time: u64, total: u64) -> Vec<u8> {
        builtin_metrics_from(30_000_000_000, time, total)
    }

    /// The built-in metrics of a process that started at `start`
    /// (nanoseconds since the epoch), with `total` of everything at `time`.
    fn builtin_metrics_from(start: u64, time: u64, total: u64) -> Vec<u8> {
        use crate::decode::tests::{kv, resource};
        use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
        use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
        use opentelemetry_proto::tonic::metrics::v1::{
            metric, number_data_point, Histogram, HistogramDataPoint, Metric, NumberDataPoint,
            ResourceMetrics, ScopeMetrics, Sum,
        };
        use prost::Message;

        let int = |key: &str, value: i64| KeyValue {
            key: key.into(),
            value: Some(AnyValue {
                value: Some(any_value::Value::IntValue(value)),
            }),
            ..KeyValue::default()
        };
        let counter = |name: &str, attributes: Vec<KeyValue>| Metric {
            name: name.into(),
            data: Some(metric::Data::Sum(Sum {
                data_points: vec![NumberDataPoint {
                    time_unix_nano: time,
                    start_time_unix_nano: start,
                    value: Some(number_data_point::Value::AsInt(
                        i64::try_from(total).expect("small"),
                    )),
                    attributes,
                    ..NumberDataPoint::default()
                }],
                aggregation_temporality: 2,
                is_monotonic: true,
            })),
            ..Metric::default()
        };
        // Every call takes 250 ms.
        let histogram = |name: &str, attributes: Vec<KeyValue>| Metric {
            name: name.into(),
            unit: "s".into(),
            data: Some(metric::Data::Histogram(Histogram {
                data_points: vec![HistogramDataPoint {
                    time_unix_nano: time,
                    start_time_unix_nano: start,
                    count: total,
                    sum: Some(0.25 * f64::from(u32::try_from(total).expect("small"))),
                    attributes,
                    ..HistogramDataPoint::default()
                }],
                aggregation_temporality: 2,
            })),
            ..Metric::default()
        };
        let work = || vec![kv("kind", "job"), kv("outcome", "ok")];
        // A plugin's calls are a stream of their own: `bookclerk.plugin`
        // moves to the `plugin` column, leaving the same attributes.
        let plugin_work = || {
            let mut attributes = work();
            attributes.push(kv("bookclerk.plugin", "libro"));
            attributes
        };
        let metrics = vec![
            counter("bookclerk.invocations", work()),
            counter("bookclerk.invocations", plugin_work()),
            histogram("bookclerk.invocation.duration", work()),
            histogram("bookclerk.invocation.duration", plugin_work()),
            histogram(
                "http.server.request.duration",
                vec![
                    kv("http.route", "/api/jobs"),
                    int("http.response.status_code", 200),
                ],
            ),
            histogram(
                "bookclerk.job.duration",
                vec![kv("kind", "scan"), kv("outcome", "ok")],
            ),
            counter(
                "bookclerk.observability.dropped",
                vec![kv("destination", "otlp"), kv("signal", "logs")],
            ),
        ];
        ExportMetricsServiceRequest {
            resource_metrics: vec![ResourceMetrics {
                resource: resource(),
                scope_metrics: vec![ScopeMetrics {
                    metrics,
                    ..ScopeMetrics::default()
                }],
                ..ResourceMetrics::default()
            }],
        }
        .encode_to_vec()
    }

    /// The web app's built-in dashboards run on the store and answer each
    /// bucket's share of a cumulative series.
    #[tokio::test]
    async fn the_built_in_dashboards_answer_per_bucket_values() {
        let dashboards: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../ui/src/lib/observability-dashboards.json"
        ))
        .expect("dashboards");
        let first = decode(Table::Metrics, &builtin_metrics(60_000_000_000, 2)).expect("decode");
        let second = decode(Table::Metrics, &builtin_metrics(180_000_000_000, 5)).expect("decode");
        let panels = dashboards["panels"].as_array().expect("panels");
        assert!(!panels.is_empty());
        let mut answers = BTreeMap::new();
        for panel in panels {
            let sql = panel["sql"]
                .as_str()
                .expect("sql")
                .replace("{bucket}", "1 minute")
                .replace("{start}", "1970-01-01T00:00:00Z");
            let tables = BTreeMap::from([(Table::Metrics, vec![first.clone(), second.clone()])]);
            let rows = run(&sql, tables, 100).await.expect(&sql);
            assert_eq!(rows.columns, ["bucket", "series", "value"], "{sql}");
            let id = panel["id"].as_str().expect("id").to_string();
            answers.insert(id, String::from_utf8(rows.rows).expect("utf8"));
        }
        let counted = r#"[["1970-01-01T00:01:00Z","ok",2.0],["1970-01-01T00:03:00Z","ok",3.0]]"#;
        // The host's stream and the plugin's add up.
        assert_eq!(
            answers["invocations"],
            r#"[["1970-01-01T00:01:00Z","ok",4.0],["1970-01-01T00:03:00Z","ok",6.0]]"#
        );
        assert_eq!(
            answers["web-requests"],
            counted.replace("\"ok\"", "\"2xx\"")
        );
        assert_eq!(
            answers["dropped"],
            counted.replace("\"ok\"", "\"otlp logs\"")
        );
        let timed =
            r#"[["1970-01-01T00:01:00Z","job",250.0],["1970-01-01T00:03:00Z","job",250.0]]"#;
        assert_eq!(answers["invocation-time"], timed);
        assert_eq!(answers["job-time"], timed.replace("\"job\"", "\"scan\""));

        // A range that starts after the streams began: their first step is
        // unknown, so that bucket is NULL rather than a partial sum.
        let sql = panels[0]["sql"]
            .as_str()
            .expect("sql")
            .replace("{bucket}", "1 minute")
            .replace("{start}", "1970-01-01T00:00:40Z");
        let tables = BTreeMap::from([(Table::Metrics, vec![first.clone(), second.clone()])]);
        let rows = run(&sql, tables, 100).await.expect(&sql);
        assert_eq!(
            String::from_utf8(rows.rows).expect("utf8"),
            r#"[["1970-01-01T00:01:00Z","ok",null],["1970-01-01T00:03:00Z","ok",6.0]]"#
        );

        // Every panel keeps a bucket with an unknown step as a NULL row,
        // instead of a partial value or no row: when every stream began
        // before the range, and when a process that started inside it has
        // a known first step beside an older one that does not.
        let late = decode(
            Table::Metrics,
            &builtin_metrics_from(50_000_000_000, 60_000_000_000, 1),
        )
        .expect("decode");
        for batches in [
            vec![first.clone(), second.clone()],
            vec![first, second, late],
        ] {
            for panel in panels {
                let sql = panel["sql"]
                    .as_str()
                    .expect("sql")
                    .replace("{bucket}", "1 minute")
                    .replace("{start}", "1970-01-01T00:00:40Z");
                let tables = BTreeMap::from([(Table::Metrics, batches.clone())]);
                let rows = run(&sql, tables, 100).await.expect(&sql);
                let answer: serde_json::Value = serde_json::from_slice(&rows.rows).expect("json");
                let first_bucket = answer
                    .as_array()
                    .expect("rows")
                    .iter()
                    .find(|row| row[0] == "1970-01-01T00:01:00Z")
                    .unwrap_or_else(|| panic!("no first bucket: {sql}"));
                assert!(first_bucket[2].is_null(), "{sql}: {answer}");
            }
        }
    }

    #[test]
    fn replies_stop_at_the_byte_cap() {
        let batch = logs(&[1, 2, 3]).remove(&Table::Logs).expect("logs");
        let (bytes, truncated) = rows_json(std::slice::from_ref(&batch[0]), 10, 300).expect("rows");
        assert!(truncated);
        assert!(bytes.len() <= 300);
        assert!(serde_json::from_slice::<serde_json::Value>(&bytes).is_ok());
        assert_eq!(column_name(""), "?");
        assert_eq!(column_name("a\nb"), "a\u{fffd}b");
        assert_eq!(column_name(&"é".repeat(200)).len(), 256);
    }
}
