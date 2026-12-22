//! Replays the checked-in `observability_store_file`,
//! `observability_store_key`, `observability_store_query` and
//! `observability_attribute` fuzz corpora in PR CI (no libFuzzer
//! required), so a stored file, key, query or attribute text that once
//! broke the store stays handled (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};

use bookclerk_plugin_observability_store::decode::decode;
use bookclerk_plugin_observability_store::files::write_parquet;
use bookclerk_plugin_observability_store::schema::Table;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::metrics::v1::{
    metric, number_data_point, Gauge, Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics,
};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;

#[path = "../../../../../fuzz/oracles/observability_store_file.rs"]
mod oracle;

#[path = "../../../../../fuzz/oracles/observability_store_query.rs"]
mod query_oracle;

#[path = "../../../../../fuzz/oracles/observability_store_key.rs"]
mod key_oracle;

#[path = "../../../../../fuzz/oracles/observability_attribute.rs"]
mod attribute_oracle;

/// The `attribute()` fuzz target's name.
const ATTRIBUTE_TARGET: &str = "observability_attribute";

/// The file-key fuzz target's name.
const KEY_TARGET: &str = "observability_store_key";

/// The stored-file fuzz target's name.
const TARGET: &str = "observability_store_file";

/// The query fuzz target's name.
const QUERY_TARGET: &str = "observability_store_query";

/// `fuzz/corpus/<target>`.
fn corpus_dir(target: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus")
        .join(target)
}

/// Regular files directly under `target`'s corpus folder, confined to it.
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = corpus_dir(target)
        .canonicalize()
        .expect("canonicalize corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    files
}

/// A string value.
fn text(value: &str) -> Option<AnyValue> {
    Some(AnyValue {
        value: Some(any_value::Value::StringValue(value.into())),
    })
}

/// The resource the host sends.
fn resource() -> Option<Resource> {
    Some(Resource {
        attributes: vec![KeyValue {
            key: "service.name".into(),
            value: text("bookclerk"),
            ..KeyValue::default()
        }],
        ..Resource::default()
    })
}

/// A logs file with one record per `(time, body)`.
fn logs_file(records: &[(u64, &str)]) -> Vec<u8> {
    let log_records = records
        .iter()
        .map(|(time, body)| LogRecord {
            time_unix_nano: *time,
            severity_number: 9,
            body: text(body),
            ..LogRecord::default()
        })
        .collect();
    let request = ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: resource(),
            scope_logs: vec![ScopeLogs {
                log_records,
                ..ScopeLogs::default()
            }],
            ..ResourceLogs::default()
        }],
    };
    file(Table::Logs, &request.encode_to_vec())
}

/// A spans file with one span starting at `start`.
fn spans_file(start: u64) -> Vec<u8> {
    let request = ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: resource(),
            scope_spans: vec![ScopeSpans {
                spans: vec![Span {
                    trace_id: vec![7; 16],
                    span_id: vec![1; 8],
                    name: "scan".into(),
                    start_time_unix_nano: start,
                    end_time_unix_nano: start + 1_500,
                    ..Span::default()
                }],
                ..ScopeSpans::default()
            }],
            ..ResourceSpans::default()
        }],
    };
    file(Table::Spans, &request.encode_to_vec())
}

/// A metrics file with one gauge point at `time` whose value is NaN.
fn metrics_file(time: u64) -> Vec<u8> {
    let request = ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: resource(),
            scope_metrics: vec![ScopeMetrics {
                metrics: vec![Metric {
                    name: "queue.depth".into(),
                    data: Some(metric::Data::Gauge(Gauge {
                        data_points: vec![NumberDataPoint {
                            time_unix_nano: time,
                            value: Some(number_data_point::Value::AsDouble(f64::NAN)),
                            ..NumberDataPoint::default()
                        }],
                    })),
                    ..Metric::default()
                }],
                ..ScopeMetrics::default()
            }],
            ..ResourceMetrics::default()
        }],
    };
    file(Table::Metrics, &request.encode_to_vec())
}

/// A store file of `table` holding the rows `request` decodes to.
fn file(table: Table, request: &[u8]) -> Vec<u8> {
    write_parquet(&decode(table, request).expect("decode")).expect("write")
}

/// A seed: the table's pick byte, then `file`.
fn seed(table: Table, file: &[u8]) -> Vec<u8> {
    let pick = Table::ALL
        .iter()
        .position(|t| *t == table)
        .and_then(|i| u8::try_from(i).ok())
        .expect("a table");
    let mut bytes = vec![pick];
    bytes.extend_from_slice(file);
    bytes
}

/// Seeds: a file of each table, a logs file read as spans (wrong columns),
/// a file cut short, a file with footer bytes flipped, and junk between
/// Parquet magic.
#[test]
fn observability_store_file_seeds_are_current() {
    let logs = logs_file(&[(1_000, "started"), (2_000, "\u{1b}[31mred")]);
    let mut flipped = logs.clone();
    let len = flipped.len();
    for byte in &mut flipped[len.saturating_sub(40)..len.saturating_sub(8)] {
        *byte ^= 0x5a;
    }
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("logs.bin", seed(Table::Logs, &logs)),
        ("spans.bin", seed(Table::Spans, &spans_file(1_000))),
        ("metrics.bin", seed(Table::Metrics, &metrics_file(1_000))),
        ("wrong_table.bin", seed(Table::Spans, &logs)),
        ("cut.bin", seed(Table::Logs, &logs[..logs.len() / 2])),
        ("flipped_footer.bin", seed(Table::Logs, &flipped)),
        ("junk.bin", seed(Table::Metrics, b"PAR1 not a file PAR1")),
    ];
    for (name, bytes) in seeds {
        let path = corpus_dir(TARGET).join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &bytes).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            bytes,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// Runs every corpus file through the shared oracle.
#[test]
fn fuzz_corpus_observability_store_file_holds_invariants() {
    let files = corpus_files(TARGET);
    assert!(!files.is_empty(), "no {TARGET} seed");
    for path in files {
        oracle::check(&std::fs::read(&path).expect("read"));
    }
}

/// Seeds: reads of each table, an aggregate, a join, a query past the row
/// cap, `EXPLAIN`, `DESCRIBE`, writes, DDL, `COPY`, `SET`, a transaction,
/// two statements, a table the store does not keep, a qualified name, a
/// table function, a control character in a column name and broken SQL.
#[test]
fn observability_store_query_seeds_are_current() {
    let seeds: [(&str, &str); 22] = [
        ("logs.sql", "SELECT time, body FROM logs ORDER BY 1 DESC"),
        (
            "spans.sql",
            "SELECT name, count(*) FROM spans GROUP BY name",
        ),
        (
            "metrics.sql",
            "SELECT name, avg(value) AS mean FROM metrics GROUP BY 1",
        ),
        (
            "join.sql",
            "SELECT l.body, s.name FROM logs l JOIN spans s ON l.trace_id = s.trace_id",
        ),
        (
            "many_rows.sql",
            "SELECT * FROM (VALUES (1), (2), (3), (4), (5), (6)) AS t(n)",
        ),
        (
            "cte.sql",
            "WITH recent AS (SELECT * FROM logs) SELECT count(*) FROM recent",
        ),
        ("explain.sql", "EXPLAIN SELECT * FROM logs"),
        ("describe.sql", "DESCRIBE logs"),
        ("insert.sql", "INSERT INTO logs SELECT * FROM logs"),
        (
            "explain_analyze_insert.sql",
            "EXPLAIN ANALYZE INSERT INTO logs SELECT * FROM logs",
        ),
        ("delete.sql", "DELETE FROM spans"),
        ("create.sql", "CREATE TABLE logs2 AS SELECT * FROM logs"),
        ("drop.sql", "DROP TABLE metrics"),
        ("copy.sql", "COPY logs TO '/tmp/out.parquet'"),
        ("set.sql", "SET datafusion.execution.batch_size = 1"),
        ("begin.sql", "BEGIN TRANSACTION"),
        ("two.sql", "SELECT 1; SELECT 2"),
        (
            "unknown_table.sql",
            "SELECT * FROM information_schema.tables",
        ),
        ("qualified.sql", "SELECT * FROM public.logs"),
        (
            "table_function.sql",
            "SELECT * FROM generate_series(1, 1000000000)",
        ),
        ("control_column.sql", "SELECT 1 AS \"a\u{7}b\""),
        ("broken.sql", "SELECT FROM WHERE ((("),
    ];
    for (name, sql) in seeds {
        let path = corpus_dir(QUERY_TARGET).join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(corpus_dir(QUERY_TARGET)).expect("corpus folder");
            std::fs::write(&path, sql).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            sql.as_bytes(),
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// Runs every query corpus file through the shared oracle.
#[test]
fn fuzz_corpus_observability_store_query_holds_invariants() {
    let files = corpus_files(QUERY_TARGET);
    assert!(!files.is_empty(), "no {QUERY_TARGET} seed");
    for path in files {
        query_oracle::check(&std::fs::read(&path).expect("read"));
    }
}

/// Seeds: each kind of value, a nested object, a missing key, a `null`,
/// an array and a scalar where an object belongs, a duplicate key, broken
/// JSON, quotes and escapes, a key with no NUL, and lines that build
/// objects of their own.
#[test]
fn observability_attribute_seeds_are_current() {
    let seeds: [(&str, &[u8]); 14] = [
        ("string.bin", b"{\"outcome\":\"ok\"}\0outcome"),
        ("number.bin", b"{\"code\":200}\0code"),
        ("float.bin", b"{\"ratio\":1.5e3}\0ratio"),
        ("boolean.bin", b"{\"slow\":false}\0slow"),
        ("nested.bin", b"{\"http\":{\"route\":\"/a\"}}\0http"),
        ("missing.bin", b"{\"outcome\":\"ok\"}\0code"),
        ("null.bin", b"{\"none\":null}\0none"),
        ("array.bin", b"[\"outcome\"]\0outcome"),
        ("scalar.bin", b"\"outcome\"\0outcome"),
        ("duplicate.bin", b"{\"a\":\"1\",\"a\":\"2\"}\0a"),
        ("broken.bin", b"{\"a\":\0a"),
        (
            "quotes.bin",
            b"{\"it's\":\"a \\\"quoted\\\" \\u00e9\"}\0it's",
        ),
        ("no_key.bin", b"{\"\":\"empty key\"}"),
        ("lines.bin", b"outcome\nok\nroute\n/api/x\nodd"),
    ];
    for (name, bytes) in seeds {
        let path = corpus_dir(ATTRIBUTE_TARGET).join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(corpus_dir(ATTRIBUTE_TARGET)).expect("corpus folder");
            std::fs::write(&path, bytes).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            bytes,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// Runs every `attribute()` corpus file through the shared oracle.
#[test]
fn fuzz_corpus_observability_attribute_holds_invariants() {
    let files = corpus_files(ATTRIBUTE_TARGET);
    assert!(!files.is_empty(), "no {ATTRIBUTE_TARGET} seed");
    for path in files {
        attribute_oracle::check(&std::fs::read(&path).expect("read"));
    }
}

/// Admission refuses what the store does not keep and writes; the corpus
/// oracle checks the rest.
#[test]
fn query_admission_refuses_unknown_tables_and_writes() {
    use bookclerk_plugin_observability_store::query::referenced_tables;
    assert!(referenced_tables("SELECT * FROM information_schema.tables").is_err());
    assert!(referenced_tables("SELECT * FROM public.logs").is_err());
    assert!(referenced_tables(r#"SELECT * FROM "Users""#).is_err());
    assert!(referenced_tables("SELECT 1; SELECT 2").is_err());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    for sql in [
        "INSERT INTO logs SELECT * FROM logs",
        "EXPLAIN ANALYZE INSERT INTO logs SELECT * FROM logs",
        "CREATE TABLE copy AS SELECT * FROM logs",
        "SET datafusion.execution.batch_size = 1",
    ] {
        let tables = referenced_tables(sql).unwrap_or_default();
        let tables = tables
            .into_iter()
            .map(|table| (table, Vec::new()))
            .collect();
        let answer = runtime.block_on(bookclerk_plugin_observability_store::query::run(
            sql, tables, 4,
        ));
        assert!(answer.is_err(), "{sql} ran");
    }
    let sql = "SELECT time, body FROM logs l JOIN spans s ON l.trace_id = s.trace_id";
    let tables = referenced_tables(sql)
        .expect("a read of two kept tables is admitted")
        .into_iter()
        .map(|table| (table, Vec::new()))
        .collect();
    let answer = runtime
        .block_on(bookclerk_plugin_observability_store::query::run(
            sql, tables, 4,
        ))
        .expect("a read runs");
    assert_eq!(answer.columns, ["time", "body"]);
}

/// Seeds: keys in the shape the store accepts for each table and level
/// (examples of the grammar, not copies of keys a store wrote), a pending
/// merge, a key at the epoch, keys with swapped times, a negative time, an
/// extra field, a missing length, an unknown table, a bad writer or level,
/// a missing, short or non-ASCII merge id, no suffix, a sign, an
/// overflowing length and a key with no folder.
#[test]
fn observability_store_key_seeds_are_current() {
    let seeds: [(&str, &str); 22] = [
        (
            "logs.key",
            "logs/2026/12/09/15/01765292400000000000-01765292400000000999-00000000000000ab-00000003-812.parquet",
        ),
        (
            "spans.key",
            "spans/2026/12/09/15/01765292400000000000-01765292401000000000-0000019b0c3f2a10-00000000-77.parquet",
        ),
        (
            "metrics.key",
            "metrics/2026/12/09/15/01765292400000000000-01765292400000000000-ffffffffffffffff-99999999-18446744073709551615.parquet",
        ),
        (
            "compacted.key",
            "logs/2026/12/09/15/01765292400000000000-01765292400000000999-00000000000000ab-00000007-4096-c0123456789abcdef.parquet",
        ),
        (
            "hourly.key",
            "metrics/2026/12/01/03/01764558000000000000-01764561599000000000-00000000000000ab-00000011-2048-hffffffffffffffff.parquet",
        ),
        (
            "pending.key",
            "logs/2026/12/09/15/01765292400000000000-01765292400000000999-00000000000000ab-00000007-4096-c00000000000000abp.parquet",
        ),
        (
            "epoch.key",
            "logs/1970/01/01/00/00000000000000000000-00000000000000000000-0000000000000000-00000000-0.parquet",
        ),
        (
            "swapped.key",
            "logs/2026/12/09/15/20-10-ab-1-9.parquet",
        ),
        (
            "negative.key",
            "logs/1969/12/31/23/-5-10-ab-1-9.parquet",
        ),
        (
            "extra_field.key",
            "logs/2026/12/09/15/1-2-ab-1-9-9.parquet",
        ),
        (
            "missing_field.key",
            "logs/2026/12/09/15/1-2-ab-1.parquet",
        ),
        (
            "unknown_table.key",
            "users/2026/12/09/15/1-2-ab-1-9.parquet",
        ),
        (
            "bad_writer.key",
            "spans/2026/12/09/15/1-2-zz-1-9.parquet",
        ),
        (
            "bad_level.key",
            "logs/2026/12/09/15/1-2-ab-1-9-x0123456789abcdef.parquet",
        ),
        (
            "no_merge_id.key",
            "logs/2026/12/09/15/1-2-ab-1-9-c.parquet",
        ),
        (
            "short_merge_id.key",
            "logs/2026/12/09/15/1-2-ab-1-9-h0123456789abcdep.parquet",
        ),
        (
            "wide_merge_id.key",
            "logs/2026/12/09/15/1-2-ab-1-9-c0123456789é.parquet",
        ),
        (
            "seven_fields.key",
            "logs/2026/12/09/15/1-2-ab-1-9-c0123456789abcdef-c.parquet",
        ),
        (
            "no_suffix.key",
            "metrics/2026/12/09/15/1-2-ab-1-9",
        ),
        (
            "plus_sign.key",
            "logs/2026/12/09/15/+1-+2-+ab-+1-+9.parquet",
        ),
        (
            "overflow.key",
            "logs/2026/12/09/15/1-2-ab-1-99999999999999999999.parquet",
        ),
        (
            "no_folder.key",
            "1-2-ab-1-9.parquet",
        ),
    ];
    for (name, key) in seeds {
        let path = corpus_dir(KEY_TARGET).join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(corpus_dir(KEY_TARGET)).expect("corpus folder");
            std::fs::write(&path, key).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            key.as_bytes(),
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

/// Runs every key corpus file through the shared oracle.
#[test]
fn fuzz_corpus_observability_store_key_holds_invariants() {
    let files = corpus_files(KEY_TARGET);
    assert!(!files.is_empty(), "no {KEY_TARGET} seed");
    for path in files {
        key_oracle::check(&std::fs::read(&path).expect("read"));
    }
}
