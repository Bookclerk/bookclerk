//! Optional PostgreSQL library database plugin.
//!
//! Alternate `[database]` backend for a networked Postgres instance. Hosts call
//! [`open`] with the configured connection URL; every connection the guest
//! opens comes out of one [`ConnectionBudget`] (`[database.postgres.connections]`).
//! See `docs/server/database.md`.

pub mod budget;
pub mod listener;
pub mod postgres;
mod socket_mediate;

pub use budget::{
    BindingLease, BindingPool, ConnectionBudget, ListenerConnection, MaintenanceConnection,
    OpenPool, DEFAULT_APPLICATION_NAME,
};
pub use listener::Subscriptions;
pub use postgres::{
    current_schema, drop_binding, drop_staged_schema, open, open_binding, open_binding_existing,
    open_staged_schema, postgres_tcp_target, postgres_url_with_database, swap_in_staged_schema,
    MIN_POSTGRES_MAJOR, MIN_POSTGRES_VERSION_NUM, STAGED_SCHEMA_PREFIX,
};
