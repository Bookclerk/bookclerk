//! The three tables the store keeps and the Arrow schema of each.
//!
//! Every table has one time column the store files and filters by (a log's
//! time, a span's start, a data point's time), stored as nanoseconds since
//! the Unix epoch in UTC. Resource and scope fields are flattened into
//! columns; the remaining attributes are one JSON object per row.

use std::sync::{Arc, OnceLock};

use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef, TimeUnit};

/// The time zone every timestamp column carries.
const UTC: &str = "UTC";

/// One of the tables a store keeps, named as queries name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Table {
    /// Log records: `logs`.
    Logs,
    /// Spans: `spans`.
    Spans,
    /// Metric data points: `metrics`.
    Metrics,
    /// Plugins' custom data points as written: `data_points`. Each
    /// dataset is also queried by its own name, as a view of its rows.
    DataPoints,
}

impl Table {
    /// Every table, in the order the store pages them out.
    pub const ALL: [Self; 4] = [Self::Logs, Self::Spans, Self::Metrics, Self::DataPoints];

    /// The table's name in SQL and its folder in the bucket.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Logs => "logs",
            Self::Spans => "spans",
            Self::Metrics => "metrics",
            Self::DataPoints => "data_points",
        }
    }

    /// Parses a table name as a query writes it (case ignored); `None` for
    /// any other name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|table| table.name().eq_ignore_ascii_case(name))
    }

    /// The column the store files rows by and filters query ranges on.
    #[must_use]
    pub fn time_column(self) -> &'static str {
        match self {
            Self::Logs | Self::Metrics | Self::DataPoints => "time",
            Self::Spans => "start_time",
        }
    }

    /// The table's Arrow schema, built once.
    #[must_use]
    pub fn schema(self) -> SchemaRef {
        /// One schema per table, built on first use.
        static SCHEMAS: OnceLock<[SchemaRef; 4]> = OnceLock::new();
        let schemas = SCHEMAS.get_or_init(|| {
            [
                Arc::new(logs_schema()),
                Arc::new(spans_schema()),
                Arc::new(metrics_schema()),
                Arc::new(data_points_schema()),
            ]
        });
        match self {
            Self::Logs => Arc::clone(&schemas[0]),
            Self::Spans => Arc::clone(&schemas[1]),
            Self::Metrics => Arc::clone(&schemas[2]),
            Self::DataPoints => Arc::clone(&schemas[3]),
        }
    }
}

/// A UTC nanosecond timestamp column.
fn timestamp(name: &str, nullable: bool) -> Field {
    Field::new(
        name,
        DataType::Timestamp(TimeUnit::Nanosecond, Some(UTC.into())),
        nullable,
    )
}

/// A text column.
fn text(name: &str, nullable: bool) -> Field {
    Field::new(name, DataType::Utf8, nullable)
}

/// The columns every table ends with: where the record came from.
fn origin_fields() -> [Field; 5] {
    [
        text("scope", true),
        text("service", true),
        text("node", true),
        text("plugin", true),
        text("attributes", false),
    ]
}

/// Schema of `logs`.
fn logs_schema() -> Schema {
    let mut fields = vec![
        timestamp("time", false),
        Field::new("severity_number", DataType::Int32, false),
        text("level", true),
        text("body", true),
        text("trace_id", true),
        text("span_id", true),
    ];
    fields.extend(origin_fields());
    Schema::new(fields)
}

/// Schema of `spans`.
fn spans_schema() -> Schema {
    let mut fields = vec![
        timestamp("start_time", false),
        timestamp("end_time", false),
        Field::new("duration_ns", DataType::Int64, false),
        text("trace_id", false),
        text("span_id", false),
        text("parent_span_id", true),
        text("name", false),
        text("kind", false),
        text("status_code", false),
        text("status_message", true),
    ];
    fields.extend(origin_fields());
    Schema::new(fields)
}

/// Schema of `metrics`.
fn metrics_schema() -> Schema {
    let mut fields = vec![
        timestamp("time", false),
        timestamp("start_time", true),
        text("name", false),
        text("unit", true),
        text("kind", false),
        Field::new("value", DataType::Float64, true),
        Field::new("count", DataType::UInt64, true),
        Field::new("min", DataType::Float64, true),
        Field::new("max", DataType::Float64, true),
        Field::new("monotonic", DataType::Boolean, true),
        text("temporality", true),
    ];
    fields.extend(origin_fields());
    Schema::new(fields)
}

/// The `blob<N>` and `double<N>` columns `data_points` carries: as many as
/// one point may hold.
pub const DATA_POINT_COLUMNS: usize = 20;

/// Schema of `data_points`: Workers Analytics Engine's columns, `index1`,
/// `blob1` to `blob20`, `double1` to `double20` and `_sample_interval`,
/// after the time and the dataset.
fn data_points_schema() -> Schema {
    let mut fields = vec![
        timestamp("time", false),
        text("dataset", false),
        text("index1", true),
    ];
    fields.extend((1..=DATA_POINT_COLUMNS).map(|n| text(&format!("blob{n}"), true)));
    fields.extend(
        (1..=DATA_POINT_COLUMNS).map(|n| Field::new(format!("double{n}"), DataType::Float64, true)),
    );
    fields.push(Field::new("_sample_interval", DataType::UInt32, false));
    fields.extend(origin_fields());
    Schema::new(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_ignore_case() {
        for table in Table::ALL {
            assert_eq!(Table::from_name(table.name()), Some(table));
            assert_eq!(
                Table::from_name(&table.name().to_ascii_uppercase()),
                Some(table)
            );
        }
        assert_eq!(Table::from_name("users"), None);
    }

    #[test]
    fn every_schema_has_its_time_column() {
        for table in Table::ALL {
            let schema = table.schema();
            let field = schema
                .field_with_name(table.time_column())
                .expect("time column");
            assert!(matches!(field.data_type(), DataType::Timestamp(..)));
            assert!(!field.is_nullable());
            assert!(schema.field_with_name("attributes").is_ok());
        }
    }
}
