//! Local observability store: keeps logs, spans and metrics in the
//! operator's bucket as Parquet and answers read-only SQL over them.
//!
//! The host routes every signal an operator marks `persist` to the store
//! (`[observability] store = true`). [`decode`] turns each OTLP batch into
//! Arrow rows, [`hot`] holds them in memory, [`files`] pages them out as
//! zstd Parquet files partitioned by table and hour (an hour too large for
//! one query's budget takes several files; [`pages`] checks a file's page
//! headers before it is decoded), and [`query`] runs DataFusion over
//! memory and the files a query's range reaches, with the SQL functions in
//! [`functions`]; [`memory`] hands what a query freed back to the system. [`store`] ties them
//! together and [`worker`] serves it as the `observabilityDestination`
//! entrypoint.

pub mod cache;
pub mod decode;
pub mod files;
pub mod functions;
pub mod hot;
pub mod maintenance;
pub mod memory;
pub mod pages;
pub mod query;
pub mod schema;
pub mod settings;
pub mod store;
pub mod worker;

#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod test_dir;
