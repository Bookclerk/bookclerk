//! Host-served `EVENTS` binding: guest publishes land in the library outbox.
//!
//! The guest never chooses its identity. Every row the [`OutboxEventPublisher`]
//! writes carries `source = plugin id` and the `Invocation.accountId` the host
//! opened the entrypoints with; the event type must be one of the consented
//! `[[events.producers]]` entries, and the payload must be JSON no larger than
//! [`MAX_EVENT_PAYLOAD_BYTES`]. Duplicate publishes (same source, type, and
//! deduplication key) coalesce onto the earlier outbox row.

use std::collections::BTreeSet;

use async_trait::async_trait;
use bookclerk_library::{
    host_events::payload_without_identity, subscription_matches_event, DomainEventRecord,
    EventCatalogSubscription, EventStreamRead, EventStreamStart, LibraryStore,
    PublishDomainEventOutcome, PublishDomainEventSpec,
};
use bookclerk_plugin_abi::{
    validate_event_read_request, DomainEvent, EventCursor, EventPublisher, EventReadPage,
    EventReadRequest, EventReadStart, Invocation, PluginError, PluginEvent, PublishOk,
    MAX_EVENT_PAYLOAD_BYTES,
};

use crate::consent::{EventAccess, PluginGrant};
use crate::rpc_session::{HOST_SHARED_ACCOUNT, OPERATOR_ACCOUNT};
use crate::PluginManifest;

/// Plugin ABI result (the wire error the guest receives).
type Result<T> = std::result::Result<T, PluginError>;

/// Catalog rows for a manifest's `[[events.consumers]]` declarations, before
/// consent narrows them.
#[must_use]
fn manifest_event_subscriptions(manifest: &PluginManifest) -> Vec<EventCatalogSubscription> {
    manifest
        .events
        .consumers
        .iter()
        .map(|s| EventCatalogSubscription {
            event_type: s.event_type.clone(),
            schema_versions: s.schema_versions.clone(),
            supports_suspend: s.supports_suspend,
            resource_class: if s.resource_class.trim().is_empty() {
                "network".into()
            } else {
                s.resource_class.clone()
            },
            filter: s.filter.clone().filter(|v| !v.is_null()),
            queue: String::new(),
            max_retries: s.max_retries,
            dead_letter_queue: None,
            retry_delay_secs: 0,
            message_retention_secs: s.message_retention_period,
            identity: false,
            from: s.from.clone(),
            link_codes: None,
        })
        .collect()
}

/// The catalog rows of a manifest's `[[events.consumers]]` that the approved
/// scopes let through, each saying whether it may learn who its events are
/// about.
///
/// A row that names its publishers keeps the approved ones, and becomes two
/// rows when only some of them may name people.
#[must_use]
pub fn granted_event_subscriptions(
    manifest: &PluginManifest,
    grant: &PluginGrant,
) -> Vec<EventCatalogSubscription> {
    let mut rows = Vec::new();
    for row in manifest_event_subscriptions(manifest) {
        if row.from.is_empty() {
            if let Some(access) = grant.event_access(&row.event_type, "") {
                rows.push(EventCatalogSubscription {
                    identity: access == EventAccess::WithIdentity,
                    ..row
                });
            }
            continue;
        }
        for access in [EventAccess::WithIdentity, EventAccess::WithoutIdentity] {
            let from: Vec<String> = row
                .from
                .iter()
                .filter(|key| grant.event_access(&row.event_type, key) == Some(access))
                .cloned()
                .collect();
            if !from.is_empty() {
                rows.push(EventCatalogSubscription {
                    identity: access == EventAccess::WithIdentity,
                    from,
                    ..row.clone()
                });
            }
        }
    }
    rows
}

/// Removes who `event` is about: the payload keys that name someone, the
/// account, and the correlation and causation ids, which can repeat them.
#[must_use]
pub fn without_identity(event: DomainEvent) -> DomainEvent {
    let payload = std::str::from_utf8(&event.payload).unwrap_or_default();
    let payload = payload_without_identity(&event.event_type, &event.account_id, payload);
    DomainEvent {
        account_id: String::new(),
        correlation_id: String::new(),
        causation_id: String::new(),
        payload: payload.into_bytes(),
        ..event
    }
}

/// What an `EVENTS` binding may read back from the outbox.
#[derive(Clone, Debug, Default)]
pub struct EventReaders {
    /// Subscriptions the approved scopes let through
    /// ([`granted_event_subscriptions`]).
    pub subscriptions: Vec<EventCatalogSubscription>,
    /// `[events].retention_days`: reads never go further back.
    pub retention_days: u64,
    /// Seconds an event must age before a read returns it
    /// ([`bookclerk_library::EVENT_STREAM_SETTLE_SECS`] in a session), so a
    /// late-committing publication is never behind a returned cursor.
    pub settle_secs: u64,
}

/// Host-owned facts a session needs before it can hand a guest an `EVENTS`
/// binding: the outbox store, the producer allowlist and what it may read.
#[derive(Clone)]
pub struct EventOutbox {
    /// Library store whose outbox receives the rows.
    store: LibraryStore,
    /// Plugin id stamped as `source` on every row.
    plugin_id: String,
    /// Consented `[[events.producers]]` event types (manifest ∩ grant).
    producers: BTreeSet<String>,
    /// Consented subscriptions `read` may return.
    readers: EventReaders,
}

impl EventOutbox {
    /// Builds the outbox hook for `plugin_id`, or `None` when `grant` lets
    /// the plugin neither publish one of its `declared` producers nor read a
    /// subscription (the guest then sees no `EVENTS` binding).
    #[must_use]
    pub fn new(
        store: LibraryStore,
        plugin_id: &str,
        declared: impl IntoIterator<Item = String>,
        grant: &PluginGrant,
        readers: EventReaders,
    ) -> Option<Self> {
        let producers: BTreeSet<String> = declared
            .into_iter()
            .filter(|event_type| grant.allows_publish(event_type))
            .collect();
        let readers = EventReaders {
            subscriptions: readers
                .subscriptions
                .into_iter()
                .filter(|sub| !sub.is_queue())
                .collect(),
            ..readers
        };
        if producers.is_empty() && readers.subscriptions.is_empty() {
            return None;
        }
        Some(Self {
            store,
            plugin_id: plugin_id.to_string(),
            producers,
            readers,
        })
    }

    /// Publisher bound to one `PluginWorker.open` invocation (account scope
    /// and default correlation / causation come from `invocation`).
    #[must_use]
    pub fn publisher(&self, invocation: &Invocation) -> OutboxEventPublisher {
        OutboxEventPublisher {
            store: self.store.clone(),
            plugin_id: self.plugin_id.clone(),
            producers: self.producers.clone(),
            readers: self.readers.clone(),
            account_id: invocation.account_id.clone(),
            correlation_id: invocation.correlation_id.clone(),
            causation_id: invocation.causation_id.clone(),
        }
    }
}

/// [`EventPublisher`] server for one invocation: validates a guest
/// [`PluginEvent`] and appends it to the library outbox.
pub struct OutboxEventPublisher {
    /// Library store whose outbox receives the rows.
    store: LibraryStore,
    /// Plugin id stamped as `source` on every row.
    plugin_id: String,
    /// Consented `[[events.producers]]` event types.
    producers: BTreeSet<String>,
    /// Consented subscriptions `read` may return.
    readers: EventReaders,
    /// `Invocation.accountId` stamped on every row.
    account_id: String,
    /// Default `correlationId` when the guest leaves it empty.
    correlation_id: String,
    /// Default `causationId` when the guest leaves it empty.
    causation_id: String,
}

impl OutboxEventPublisher {
    /// The store account whose events a read is limited to; `None` for a
    /// session the host opened for itself ([`HOST_SHARED_ACCOUNT`],
    /// [`OPERATOR_ACCOUNT`]) or for nobody, which reads every account's.
    fn account_scope(&self) -> Option<&str> {
        match self.account_id.as_str() {
            "" | HOST_SHARED_ACCOUNT | OPERATOR_ACCOUNT => None,
            account => Some(account),
        }
    }

    /// Validates `event` and builds the outbox row the host will insert.
    ///
    /// # Errors
    ///
    /// * `forbidden` when `eventType` is not a consented producer.
    /// * `payload_too_large` when `payload` exceeds [`MAX_EVENT_PAYLOAD_BYTES`].
    /// * `invalid_params` when `payload` is not UTF-8 JSON.
    pub fn spec(&self, event: PluginEvent) -> Result<PublishDomainEventSpec> {
        let event_type = event.event_type.trim();
        if event_type.is_empty() || event.event_type != event_type {
            return Err(PluginError::invalid_params(
                "eventType is required and must not have surrounding whitespace",
            ));
        }
        if !self.producers.contains(event_type) {
            return Err(PluginError::forbidden(format!(
                "plugin `{}` is not granted to publish `{event_type}`; declare it under \
                 [[events.producers]] and re-approve",
                self.plugin_id
            )));
        }
        if event.payload.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
            return Err(PluginError::payload_too_large(format!(
                "event payload of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
                event.payload.len()
            )));
        }
        let payload = if event.payload.is_empty() {
            "{}".to_string()
        } else {
            let text = String::from_utf8(event.payload)
                .map_err(|_| PluginError::invalid_params("event payload must be UTF-8 JSON"))?;
            serde_json::from_str::<serde::de::IgnoredAny>(&text).map_err(|err| {
                PluginError::invalid_params(format!("event payload must be JSON: {err}"))
            })?;
            text
        };
        let dedup_key = if event.deduplication_key.trim().is_empty() {
            // The outbox requires a key; a fresh one publishes unconditionally.
            uuid::Uuid::new_v4().to_string()
        } else {
            event.deduplication_key
        };
        let inherit = |own: String, default: &str| {
            if own.trim().is_empty() {
                default.to_string()
            } else {
                own
            }
        };
        Ok(PublishDomainEventSpec {
            id: String::new(),
            event_type: event_type.to_string(),
            schema_version: i64::from(event.schema_version.max(1)),
            account_id: self.account_id.clone(),
            source: self.plugin_id.clone(),
            correlation_id: inherit(event.correlation_id, &self.correlation_id),
            causation_id: inherit(event.causation_id, &self.causation_id),
            dedup_key,
            payload,
            ordering_key: String::new(),
            ..PublishDomainEventSpec::default()
        })
    }
}

#[async_trait(?Send)]
impl EventPublisher for OutboxEventPublisher {
    async fn publish(&self, event: PluginEvent) -> Result<PublishOk> {
        let spec = self.spec(event)?;
        match self.store.publish_domain_event(spec).await {
            Ok(PublishDomainEventOutcome::Created { id }) => Ok(PublishOk {
                event_id: id,
                duplicate: false,
            }),
            Ok(PublishDomainEventOutcome::Duplicate { existing_id }) => Ok(PublishOk {
                event_id: existing_id,
                duplicate: true,
            }),
            Err(err) => Err(PluginError::unavailable(format!(
                "outbox publish failed: {err}"
            ))),
        }
    }

    async fn read(&self, request: EventReadRequest) -> Result<EventReadPage> {
        // Answering for one account says whose events they are, so a session
        // opened for an account reads only what may name it.
        let account = self.account_scope();
        let readable = |sub: &&EventCatalogSubscription| account.is_none() || sub.identity;
        let consented: BTreeSet<String> = self
            .readers
            .subscriptions
            .iter()
            .filter(readable)
            .map(|sub| sub.event_type.clone())
            .collect();
        if consented.is_empty() && !self.readers.subscriptions.is_empty() {
            return Err(PluginError::forbidden(
                "reading one account's events needs an approved `identity` on the \
                 [[events.consumers]] row",
            ));
        }
        let query = validate_event_read_request(&request, &consented)?;
        let read = EventStreamRead {
            start: match &query.start {
                EventReadStart::Oldest => EventStreamStart::Oldest,
                EventReadStart::Since(since) => EventStreamStart::Since(*since),
                EventReadStart::After(cursor) => EventStreamStart::After {
                    created_at: cursor.created_at().to_string(),
                    id: cursor.id().to_string(),
                },
            },
            subscriptions: self
                .readers
                .subscriptions
                .iter()
                .filter(readable)
                .filter(|sub| query.types.contains(&sub.event_type))
                .cloned()
                .collect(),
            account_id: account.map(str::to_owned),
            plugin_key: self.plugin_id.clone(),
            retention_days: self.readers.retention_days,
            settle_secs: self.readers.settle_secs,
            limit: usize::try_from(query.limit).unwrap_or(usize::MAX),
            now: chrono::Utc::now(),
        };
        let page = self
            .store
            .read_event_stream(&read)
            .await
            .map_err(|err| PluginError::unavailable(format!("outbox read failed: {err}")))?;
        let cursor = match &page.last_scanned {
            Some((created_at, id)) => EventCursor::new(created_at.clone(), id.clone())
                .map_err(|_| PluginError::internal("outbox row has no valid position"))?
                .encode(),
            None => request.after,
        };
        Ok(EventReadPage {
            events: page
                .events
                .iter()
                .map(|event| {
                    // A row that may name people wins over one that may not.
                    let named = read
                        .subscriptions
                        .iter()
                        .any(|sub| sub.identity && subscription_matches_event(sub, event));
                    let answer = read_event(event);
                    if named {
                        answer
                    } else {
                        without_identity(answer)
                    }
                })
                .collect(),
            cursor,
            more: page.more,
            expired_event_ids: page.expired_event_ids,
            truncated: page.truncated,
        })
    }
}

/// Maps an outbox row onto the ABI event a read returns: not a delivery, so
/// `deliveryAttempt` is zero and the event id is the deduplication key.
fn read_event(event: &DomainEventRecord) -> DomainEvent {
    DomainEvent {
        event_id: event.id.clone(),
        event_type: event.event_type.clone(),
        schema_version: u32::try_from(event.schema_version).unwrap_or(1),
        occurred_at_unix_ms: u64::try_from(event.occurred_at.timestamp_millis()).unwrap_or(0),
        account_id: event.account_id.clone(),
        source: event.source.clone(),
        correlation_id: event.correlation_id.clone(),
        causation_id: event.causation_id.clone(),
        deduplication_key: event.id.clone(),
        delivery_attempt: 0,
        payload: event.payload.as_bytes().to_vec(),
        ..DomainEvent::default()
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::PluginErrorCode;
    use bookclerk_plugin_manifest::Scope;

    async fn memory_store() -> LibraryStore {
        LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("memory store"),
        )
    }

    /// A grant to publish `types`.
    fn granted(types: &[&str]) -> PluginGrant {
        PluginGrant {
            scopes: types.iter().map(|event| Scope::publish(event)).collect(),
            ..PluginGrant::empty()
        }
    }

    /// Three consumers: progress with identity, downloads, and a plugin
    /// event from two publishers whose identity is also wanted.
    fn consumer_manifest() -> PluginManifest {
        PluginManifest::parse(
            r#"
api_version = 3
id = "reader"
version = "0.1.0"
runtime = "native"
command = "./guest"

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"
supports_suspend = true
message_retention_period = 3600

[[events.consumers]]
type = "progress_updated"
identity = { reason = "Finds your shelf." }

[[events.consumers]]
type = "price_dropped"
identity = { reason = "Tells the right person." }
from = ["platform:bookclerk/source-chirp", "platform:bookclerk/source-libro"]
"#,
        )
        .expect("manifest")
    }

    /// The rows `scopes` let through, as (type, identity, publishers).
    fn rows(scopes: &[&str]) -> Vec<(String, bool, Vec<String>)> {
        let grant = PluginGrant {
            scopes: scopes.iter().map(|s| s.parse().expect("scope")).collect(),
            ..crate::consent::consent_request_alias(&consumer_manifest())
        };
        granted_event_subscriptions(&consumer_manifest(), &grant)
            .into_iter()
            .map(|row| (row.event_type, row.identity, row.from))
            .collect()
    }

    #[test]
    fn only_approved_scopes_become_subscriptions() {
        assert_eq!(rows(&[]), []);
        assert_eq!(
            rows(&["library.downloads:read"]),
            [("book_acquired".to_string(), false, vec![])]
        );
        assert_eq!(
            rows(&["activity.progress:read"]),
            [("progress_updated".to_string(), false, vec![])]
        );
        assert_eq!(
            rows(&["activity.progress:read", "activity.progress.identity:read"]),
            [("progress_updated".to_string(), true, vec![])]
        );
        let grant = PluginGrant {
            scopes: ["library.downloads:read".parse().expect("scope")].into(),
            ..PluginGrant::empty()
        };
        let row = &granted_event_subscriptions(&consumer_manifest(), &grant)[0];
        assert!(row.supports_suspend);
        assert_eq!(row.message_retention_secs, Some(3600));
    }

    #[test]
    fn a_row_splits_when_only_some_publishers_may_name_people() {
        assert_eq!(
            rows(&[
                "plugins.price_dropped@platform:bookclerk/source-chirp:read",
                "plugins.price_dropped.identity@platform:bookclerk/source-chirp:read",
                "plugins.price_dropped@platform:bookclerk/source-libro:read",
            ]),
            [
                (
                    "price_dropped".to_string(),
                    true,
                    vec!["platform:bookclerk/source-chirp".to_string()]
                ),
                (
                    "price_dropped".to_string(),
                    false,
                    vec!["platform:bookclerk/source-libro".to_string()]
                ),
            ]
        );
    }

    #[test]
    fn an_event_without_identity_names_nobody() {
        let event = without_identity(DomainEvent {
            event_type: "progress_updated".into(),
            account_id: "acct".into(),
            correlation_id: "acct-1".into(),
            causation_id: "acct-2".into(),
            payload: br#"{"userId":"u1","editionId":"e1"}"#.to_vec(),
            ..DomainEvent::default()
        });
        assert_eq!(event.account_id, "");
        assert_eq!(event.correlation_id, "");
        assert_eq!(event.causation_id, "");
        assert_eq!(event.payload, br#"{"editionId":"e1"}"#);
    }

    fn invocation(account: &str) -> Invocation {
        Invocation {
            id: "inv-1".into(),
            account_id: account.into(),
            correlation_id: "corr-inv".into(),
            causation_id: "cause-inv".into(),
            ..Invocation::default()
        }
    }

    async fn publisher(declared: &[&str], grant: &[&str]) -> Option<OutboxEventPublisher> {
        let store = memory_store().await;
        EventOutbox::new(
            store,
            "demo",
            declared.iter().map(|t| (*t).to_string()),
            &granted(grant),
            EventReaders::default(),
        )
        .map(|outbox| outbox.publisher(&invocation("acct")))
    }

    #[tokio::test]
    async fn outbox_is_absent_without_a_declared_and_granted_producer() {
        assert!(publisher(&[], &["demo_pinged"]).await.is_none());
        assert!(publisher(&["demo_pinged"], &[]).await.is_none());
        assert!(publisher(&["demo_pinged"], &["other"]).await.is_none());
        assert!(publisher(&["demo_pinged"], &["demo_pinged"])
            .await
            .is_some());
    }

    #[tokio::test]
    async fn host_event_types_never_reach_a_plugin_publisher() {
        // A grant recorded before the reservation still cannot publish
        // `book_acquired`: the host emits it once a source's acquire returns.
        assert!(publisher(&["book_acquired"], &["book_acquired"])
            .await
            .is_none());
        let mixed = publisher(
            &["book_acquired", "demo_pinged"],
            &["book_acquired", "demo_pinged"],
        )
        .await
        .expect("other producers stay");
        let err = mixed
            .spec(PluginEvent {
                event_type: "book_acquired".into(),
                ..PluginEvent::default()
            })
            .expect_err("host-emitted");
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Forbidden);
    }

    #[tokio::test]
    async fn spec_forces_source_account_and_inherits_trace_ids() {
        let publisher = publisher(&["demo_pinged"], &["demo_pinged"])
            .await
            .expect("publisher");
        let spec = publisher
            .spec(PluginEvent {
                event_type: "demo_pinged".into(),
                deduplication_key: "k1".into(),
                payload: br#"{"n":1}"#.to_vec(),
                ..PluginEvent::default()
            })
            .expect("spec");
        assert_eq!(spec.source, "demo");
        assert_eq!(spec.account_id, "acct");
        assert_eq!(spec.schema_version, 1);
        assert_eq!(spec.correlation_id, "corr-inv");
        assert_eq!(spec.causation_id, "cause-inv");
        assert_eq!(spec.dedup_key, "k1");
        assert_eq!(spec.payload, r#"{"n":1}"#);

        let explicit = publisher
            .spec(PluginEvent {
                event_type: "demo_pinged".into(),
                schema_version: 3,
                correlation_id: "corr-own".into(),
                causation_id: "cause-own".into(),
                ..PluginEvent::default()
            })
            .expect("spec");
        assert_eq!(explicit.schema_version, 3);
        assert_eq!(explicit.correlation_id, "corr-own");
        assert_eq!(explicit.causation_id, "cause-own");
        assert_eq!(explicit.payload, "{}");
        assert!(!explicit.dedup_key.is_empty(), "empty key mints one");
    }

    #[tokio::test]
    async fn spec_rejects_ungranted_types_oversize_and_non_json_payloads() {
        let publisher = publisher(&["demo_pinged", "demo_other"], &["demo_pinged"])
            .await
            .expect("publisher");
        let code = |event: PluginEvent| publisher.spec(event).expect_err("rejected").code;
        assert_eq!(
            code(PluginEvent {
                event_type: "demo_other".into(),
                ..PluginEvent::default()
            }),
            PluginErrorCode::Forbidden
        );
        assert_eq!(
            code(PluginEvent {
                event_type: "book_acquired".into(),
                ..PluginEvent::default()
            }),
            PluginErrorCode::Forbidden
        );
        assert_eq!(
            code(PluginEvent {
                event_type: " demo_pinged".into(),
                ..PluginEvent::default()
            }),
            PluginErrorCode::InvalidParams
        );
        assert_eq!(
            code(PluginEvent {
                event_type: "demo_pinged".into(),
                payload: vec![b'{'; MAX_EVENT_PAYLOAD_BYTES as usize + 1],
                ..PluginEvent::default()
            }),
            PluginErrorCode::PayloadTooLarge
        );
        assert_eq!(
            code(PluginEvent {
                event_type: "demo_pinged".into(),
                payload: b"not json".to_vec(),
                ..PluginEvent::default()
            }),
            PluginErrorCode::InvalidParams
        );
        assert_eq!(
            code(PluginEvent {
                event_type: "demo_pinged".into(),
                payload: vec![0xff, 0xfe],
                ..PluginEvent::default()
            }),
            PluginErrorCode::InvalidParams
        );
    }

    #[tokio::test]
    async fn publish_writes_the_outbox_and_coalesces_duplicates() {
        let store = memory_store().await;
        let outbox = EventOutbox::new(
            store.clone(),
            "demo",
            vec!["demo_pinged".to_string()],
            &granted(&["demo_pinged"]),
            EventReaders::default(),
        )
        .expect("outbox");
        let publisher = outbox.publisher(&invocation("acct"));
        let event = PluginEvent {
            event_type: "demo_pinged".into(),
            deduplication_key: "ping-1".into(),
            payload: br#"{"n":1}"#.to_vec(),
            ..PluginEvent::default()
        };
        let first = publisher.publish(event.clone()).await.expect("publish");
        assert!(!first.duplicate);
        let again = publisher.publish(event).await.expect("publish");
        assert!(again.duplicate);
        assert_eq!(again.event_id, first.event_id);

        let row = store
            .get_domain_event(&first.event_id)
            .await
            .expect("query")
            .expect("row");
        assert_eq!(row.event_type, "demo_pinged");
        assert_eq!(row.source, "demo");
        assert_eq!(row.account_id, "acct");
        assert_eq!(row.payload, r#"{"n":1}"#);

        let fresh = publisher
            .publish(PluginEvent {
                event_type: "demo_pinged".into(),
                payload: br#"{"n":2}"#.to_vec(),
                ..PluginEvent::default()
            })
            .await
            .expect("publish");
        assert!(
            !fresh.duplicate,
            "empty dedup key publishes unconditionally"
        );
        assert_ne!(fresh.event_id, first.event_id);
        assert_eq!(store.list_domain_events(10).await.expect("list").len(), 2);
    }

    /// A reader-only outbox for `reader` consenting to `demo_pinged`.
    fn reader_outbox(store: &LibraryStore) -> EventOutbox {
        EventOutbox::new(
            store.clone(),
            "reader",
            Vec::<String>::new(),
            &PluginGrant::empty(),
            EventReaders {
                subscriptions: vec![
                    EventCatalogSubscription {
                        identity: true,
                        ..EventCatalogSubscription::new("demo_pinged", vec![1])
                    },
                    EventCatalogSubscription::queue("jobs"),
                ],
                retention_days: 7,
                // Reads right after publishing; production waits
                // `EVENT_STREAM_SETTLE_SECS`.
                settle_secs: 0,
            },
        )
        .expect("a consented consumer alone yields a binding")
    }

    /// Publishes `count` `event_type` rows from `producer` under `account`.
    async fn seed(store: &LibraryStore, event_type: &str, account: &str, count: usize) {
        let outbox = EventOutbox::new(
            store.clone(),
            "producer",
            vec![event_type.to_string()],
            &granted(&[event_type]),
            EventReaders::default(),
        )
        .expect("producer");
        let publisher = outbox.publisher(&invocation(account));
        for n in 0..count {
            publisher
                .publish(PluginEvent {
                    event_type: event_type.into(),
                    payload: format!(r#"{{"n":{n}}}"#).into_bytes(),
                    ..PluginEvent::default()
                })
                .await
                .expect("publish");
        }
    }

    #[tokio::test]
    async fn reads_name_people_only_with_an_approved_identity() {
        let store = memory_store().await;
        seed(&store, "demo_pinged", "acct", 1).await;
        let outbox = |identity| {
            EventOutbox::new(
                store.clone(),
                "reader",
                Vec::<String>::new(),
                &PluginGrant::empty(),
                EventReaders {
                    subscriptions: vec![EventCatalogSubscription {
                        identity,
                        ..EventCatalogSubscription::new("demo_pinged", vec![1])
                    }],
                    retention_days: 7,
                    settle_secs: 0,
                },
            )
            .expect("reader")
        };
        let account = |identity: bool, account: &str| {
            let reader = outbox(identity).publisher(&invocation(account));
            async move { reader.read(EventReadRequest::default()).await }
        };
        let plain = account(false, "").await.expect("read");
        assert_eq!(plain.events[0].account_id, "");
        assert_eq!(plain.events[0].correlation_id, "");
        let shared = account(false, HOST_SHARED_ACCOUNT).await.expect("read");
        assert_eq!(shared.events, plain.events);
        let named = account(true, "").await.expect("read");
        assert_eq!(named.events[0].account_id, "acct");
        // Reading one account's events says whose they are.
        assert_eq!(account(true, "acct").await.expect("read").events.len(), 1);
        let err = account(false, "acct").await.expect_err("refused");
        assert_eq!(err.code, PluginErrorCode::Forbidden);
    }

    #[tokio::test]
    async fn a_reader_only_binding_reads_but_cannot_publish() {
        let store = memory_store().await;
        seed(&store, "demo_pinged", "acct", 2).await;
        seed(&store, "demo_other", "acct", 1).await;
        let reader = reader_outbox(&store).publisher(&invocation(""));

        let page = reader
            .read(EventReadRequest::default())
            .await
            .expect("read");
        assert_eq!(page.events.len(), 2, "only the consented type");
        assert!(!page.more);
        assert!(!page.truncated);
        assert!(page.expired_event_ids.is_empty());
        for event in &page.events {
            assert_eq!(event.event_type, "demo_pinged");
            assert_eq!(event.source, "producer");
            assert_eq!(event.delivery_attempt, 0);
            assert_eq!(event.deduplication_key, event.event_id);
        }
        assert!(EventCursor::decode(&page.cursor).is_ok());

        let err = reader
            .publish(PluginEvent {
                event_type: "demo_pinged".into(),
                ..PluginEvent::default()
            })
            .await
            .expect_err("a consumer is not a producer");
        assert_eq!(err.code, PluginErrorCode::Forbidden);
    }

    #[tokio::test]
    async fn read_refuses_types_outside_the_consent() {
        let store = memory_store().await;
        let reader = reader_outbox(&store).publisher(&invocation(""));
        for event_type in ["demo_other", "jobs", ""] {
            let err = reader
                .read(EventReadRequest {
                    types: vec![event_type.into()],
                    ..EventReadRequest::default()
                })
                .await
                .expect_err("not consented");
            assert_ne!(err.code, PluginErrorCode::Unavailable, "{event_type:?}");
        }
        let err = reader
            .read(EventReadRequest {
                types: vec!["demo_other".into()],
                ..EventReadRequest::default()
            })
            .await
            .expect_err("not consented");
        assert_eq!(err.code, PluginErrorCode::Forbidden);
    }

    #[tokio::test]
    async fn an_account_scoped_read_sees_only_its_account() {
        let store = memory_store().await;
        seed(&store, "demo_pinged", "acct-a", 2).await;
        seed(&store, "demo_pinged", "acct-b", 3).await;
        let outbox = reader_outbox(&store);
        let read = |account: &'static str| {
            let reader = outbox.publisher(&invocation(account));
            async move {
                reader
                    .read(EventReadRequest::default())
                    .await
                    .expect("read")
                    .events
            }
        };
        let a = read("acct-a").await;
        assert_eq!(a.len(), 2);
        assert!(a.iter().all(|e| e.account_id == "acct-a"));
        assert_eq!(read("acct-b").await.len(), 3);
        for whole in ["", HOST_SHARED_ACCOUNT, OPERATOR_ACCOUNT] {
            assert_eq!(read(whole).await.len(), 5, "`{whole}` sees all");
        }
    }

    #[tokio::test]
    async fn the_cursor_continues_a_read_without_repeats() {
        let store = memory_store().await;
        seed(&store, "demo_pinged", "acct", 5).await;
        let reader = reader_outbox(&store).publisher(&invocation(""));
        let mut seen = Vec::new();
        let mut after = String::new();
        loop {
            let page = reader
                .read(EventReadRequest {
                    after: after.clone(),
                    limit: 2,
                    ..EventReadRequest::default()
                })
                .await
                .expect("read");
            assert!(page.events.len() <= 2);
            seen.extend(page.events.into_iter().map(|e| e.event_id));
            after = page.cursor;
            if !page.more {
                break;
            }
        }
        assert_eq!(seen.len(), 5);
        let unique: BTreeSet<_> = seen.iter().collect();
        assert_eq!(unique.len(), 5);

        let tail = reader
            .read(EventReadRequest {
                after: after.clone(),
                ..EventReadRequest::default()
            })
            .await
            .expect("read");
        assert!(tail.events.is_empty());
        assert_eq!(tail.cursor, after, "an empty page keeps the position");

        let err = reader
            .read(EventReadRequest {
                after: "v1.zz".into(),
                ..EventReadRequest::default()
            })
            .await
            .expect_err("bad cursor");
        assert_eq!(err.code, PluginErrorCode::InvalidCursor);
    }
}
