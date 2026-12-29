//! Tests of `bookclerk_library::store::event_outbox`, moved out of the library's
//! unit-test build so its test compile stays small.

// The tests below `use super::*`: these are the private imports of the module
// they were children of, so the names they used still resolve.
#![allow(unused_imports)]

pub use bookclerk_library::store::event_outbox::*;

/// The parent module's tests, moved out of the library crate.
#[path = "event_outbox_guard_tests.rs"]
pub mod guard_tests;

/// Tests of the batched outbox work.
#[path = "event_outbox_batch_tests.rs"]
mod batch_tests;

use super::edition_files::TitleHolding;
use super::{current_trace_parent, now_str, parse_dt, parse_dt_opt, LibraryStore};
use crate::column_read::SelectColumnExt;
use crate::entities::{
    domain_events, event_deliveries, event_outbox_stats, event_subscriber_nodes, plugin_instances,
};
use crate::error::{LibraryError, Result};
use crate::models::{
    catalog_subscribers_for_event, collapse_live_subscriber_nodes, event_matches_wake_grants,
    is_valid_queue_name, job_backoff_run_after, queue_name_or_bus, subscription_matches_event,
    AcquireStatus, DomainEventRecord, EventCatalogSubscription, EventDeliveryFence,
    EventDeliveryMetrics, EventDeliveryRecord, EventStreamPage, EventStreamRead, EventStreamStart,
    EventSubscriber, EventSubscriberCatalogRecord, EventSubscriberNodeRecord, PendingWakeProgress,
    PublishDomainEventOutcome, PublishDomainEventSpec, CORE_EVENTS_QUEUE,
    EVENT_DELIVERY_DEFAULT_RETENTION_SECS, EVENT_RESOURCE_CLASS_NETWORK,
    EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS, HOST_CONSUMER_PREFIX, QUEUE_CONTENT_TYPE_BYTES,
    QUEUE_CONTENT_TYPE_JSON, QUEUE_CONTENT_TYPE_TEXT,
};
use crate::store_support::{bump_if_stamped, bump_on, exec_bumped_via, sea_probe, Bump, LiveTopic};
use crate::EntityKind;
use anyhow::anyhow;
use chrono::{Duration, Utc};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, StreamTrait, TransactionTrait,
};
use std::sync::atomic::{AtomicU32, Ordering};
use uuid::Uuid;
