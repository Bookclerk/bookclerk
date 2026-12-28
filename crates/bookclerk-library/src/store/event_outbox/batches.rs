//! Batched outbox work: dispatching, leasing and acking many deliveries in a
//! few statements.
//!
//! A scan or an acquire publishes several events per title, and every host
//! consumer gets a delivery of each. Leased, read and acked one by one, each
//! delivery costs a handful of database requests, and one per delivery ahead
//! of it on the same ordering key. The methods here do the same work per
//! batch, so a backlog costs a few requests however long it is.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use sea_orm::FromQueryResult;

use super::*;
use crate::store::write_batches::fits_one_request;

/// Binds the lease `UPDATE` uses besides its delivery ids: the new state,
/// owner, expiry, stamp and the filter on the old state, with room for a
/// few more.
const LEASE_FIXED_BINDS: usize = 16;

/// Binds one fence adds to an ack `UPDATE` at most: owner, generation and
/// delivery id.
const ACK_BINDS_PER_FENCE: usize = 3;

/// Binds one event adds to each dispatch statement: its id in the filter,
/// and its id and creation stamp in the `CASE`.
const DISPATCH_BINDS_PER_EVENT: usize = 3;

/// An outbox event no delivery was created for yet.
#[derive(Debug, Clone)]
pub struct UndispatchedEvent {
    /// The event.
    pub event: DomainEventRecord,
    /// True when an earlier dispatch froze its subscriber list and stopped
    /// before the last page, so the rest must come from that list
    /// ([`LibraryStore::dispatch_event_deliveries`]).
    pub resuming: bool,
}

/// The oldest delivery that holds back later ones of one ordering key.
#[derive(Debug, FromQueryResult)]
struct Barrier {
    /// The subscriber.
    plugin_id: String,
    /// The ordering key, never empty.
    ordering_key: String,
    /// Creation stamp of the oldest delivery that is not finished.
    oldest: String,
}

/// Where each `(subscriber, ordering key)` lane is held back: a delivery
/// created after the stamp has to wait.
#[derive(Debug, Default)]
pub(super) struct FifoBarriers(HashMap<(String, String), String>);

impl FifoBarriers {
    /// Reads the oldest unfinished delivery of every ordering key in
    /// `candidates`, in one grouped read.
    ///
    /// # Arguments
    ///
    /// * `db` - The connection.
    /// * `candidates` - One claim page.
    /// * `only` - Restricts which unfinished deliveries hold a lane back;
    ///   `None` counts all of them, the candidates included.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub(super) async fn read<C: ConnectionTrait>(
        db: &C,
        candidates: &[event_deliveries::Model],
        only: Option<Condition>,
    ) -> Result<Self> {
        // Only the pairs that occur: every subscriber with every key could be
        // many times as many rows as the page has.
        let mut keys_of: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for row in candidates.iter().filter(|row| !row.ordering_key.is_empty()) {
            keys_of
                .entry(&row.plugin_id)
                .or_default()
                .insert(&row.ordering_key);
        }
        if keys_of.is_empty() {
            return Ok(Self::default());
        }
        let mut lanes = Condition::any();
        for (plugin, keys) in keys_of {
            lanes = lanes.add(
                Condition::all()
                    .add(event_deliveries::Column::PluginId.eq(plugin))
                    .add(event_deliveries::Column::OrderingKey.is_in(keys)),
            );
        }
        let mut query = event_deliveries::Entity::find()
            .select_only()
            .column(event_deliveries::Column::PluginId)
            .column(event_deliveries::Column::OrderingKey)
            .column_as(event_deliveries::Column::CreatedAt.min(), "oldest")
            .filter(lanes)
            .filter(event_deliveries::Column::State.is_in([STATE_PENDING, STATE_RUNNING]));
        if let Some(only) = only {
            query = query.filter(only);
        }
        let rows = query
            .group_by(event_deliveries::Column::PluginId)
            .group_by(event_deliveries::Column::OrderingKey)
            .into_model::<Barrier>()
            .all(db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(Self(
            rows.into_iter()
                .map(|row| ((row.plugin_id, row.ordering_key), row.oldest))
                .collect(),
        ))
    }

    /// Whether an earlier unfinished delivery holds `candidate` back.
    pub(super) fn blocks(&self, candidate: &event_deliveries::Model) -> bool {
        !candidate.ordering_key.is_empty()
            && self
                .0
                .get(&(candidate.plugin_id.clone(), candidate.ordering_key.clone()))
                .is_some_and(|oldest| *oldest < candidate.created_at)
    }

    /// Holds back everything after `row`, which stays pending.
    fn hold_after(&mut self, row: &event_deliveries::Model) {
        if row.ordering_key.is_empty() {
            return;
        }
        let oldest = self
            .0
            .entry((row.plugin_id.clone(), row.ordering_key.clone()))
            .or_insert_with(|| row.created_at.clone());
        if row.created_at < *oldest {
            oldest.clone_from(&row.created_at);
        }
    }
}

/// The subscriptions one claim checks its candidates against, read once per
/// subscriber.
#[derive(Debug, Default)]
pub(super) struct NodeCatalog(HashMap<String, Option<Vec<EventCatalogSubscription>>>);

impl NodeCatalog {
    /// Whether this node's subscriptions for `plugin_id` cover `event`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub(super) async fn covers<C: ConnectionTrait>(
        &mut self,
        db: &C,
        node_id: &str,
        plugin_id: &str,
        event: &DomainEventRecord,
    ) -> Result<bool> {
        if !self.0.contains_key(plugin_id) {
            let subs = node_plugin_subscriptions(db, node_id, plugin_id).await?;
            self.0.insert(plugin_id.to_string(), subs);
        }
        Ok(self
            .0
            .get(plugin_id)
            .and_then(Option::as_ref)
            .is_some_and(|subs| {
                subs.iter()
                    .any(|sub| subscription_matches_event(sub, event))
            }))
    }
}

/// Whether the event of `model` exists and this node's catalog covers it.
///
/// # Errors
///
/// Returns [`LibraryError::Orm`] when a read fails.
pub(super) async fn delivery_matches_catalog<C: ConnectionTrait>(
    db: &C,
    catalog: &mut NodeCatalog,
    node_id: &str,
    model: &event_deliveries::Model,
) -> Result<bool> {
    let Some(event) = domain_events::Entity::find_by_id(&model.event_id)
        .one(db)
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(false);
    };
    catalog
        .covers(db, node_id, &model.plugin_id, &map_event(event)?)
        .await
}

/// The statements that dispatch `group` in one atomic batch: one `INSERT`
/// for each entry of `inserts` in order, then the statistics, the events'
/// new state and the live counter.
///
/// # Arguments
///
/// * `group` - The events, oldest first.
/// * `inserts` - Per subscriber and retry limit, the indexes in `group` of
///   the events it gets.
fn dispatch_statements(
    group: &[&DomainEventRecord],
    inserts: &BTreeMap<(&str, i64), Vec<usize>>,
) -> Vec<bookclerk_plugin_abi::TypedDbStatement> {
    let now = Utc::now();
    let now_s = now.to_rfc3339();
    let mut statements = Vec::with_capacity(inserts.len() + 4);
    for ((plugin_id, max_attempts), members) in inserts {
        // Claims order a lane by creation stamp, so two events of one
        // ordering key must not share one.
        let stamps = vec!["WHEN ? THEN ?"; members.len()].join(" ");
        let ids = vec!["?"; members.len()].join(", ");
        let mut binds = vec![
            batch::text(plugin_id),
            batch::text(plugin_id),
            batch::text(plugin_id),
            batch::int(*max_attempts),
            batch::text(&now_s),
        ];
        for index in members {
            let offset = i64::try_from(*index).unwrap_or(i64::MAX);
            binds.push(batch::text(&group[*index].id));
            binds.push(batch::text(
                &(now + Duration::microseconds(offset)).to_rfc3339(),
            ));
        }
        binds.push(batch::text(&now_s));
        binds.push(batch::text(&now_s));
        binds.extend(members.iter().map(|index| batch::text(&group[*index].id)));
        statements.push(batch::exec(
            &format!(
                "INSERT OR IGNORE INTO event_deliveries (\
                    id, event_id, plugin_id, idempotency_key, state, attempt_count, \
                    max_attempts, lease_owner, lease_expires_at, lease_generation, \
                    run_after, invocation_sequence, resume_pending, checkpoint_json, \
                    checkpoint_schema_version, ordering_key, outcome, error_message, \
                    created_at, updated_at, cancel_requested, resource_class, \
                    wake_event_type, wake_filter_json, wake_grants_json, queue_name, \
                    trace_parent\
                 ) SELECT e.id || ':' || ?, e.id, ?, e.id || ':' || ?, 'pending', 0, \
                    ?, NULL, NULL, 0, \
                    MAX(?, e.deliver_after), 0, 0, NULL, \
                    0, e.ordering_key, NULL, NULL, \
                    CASE e.id {stamps} ELSE ? END, ?, 0, 'network', \
                    '', '', '', e.queue_name, \
                    e.trace_parent \
                 FROM domain_events e \
                 WHERE e.id IN ({ids}) AND e.dispatch_state = 'pending' \
                    AND e.dispatch_snapshot_json = ''"
            ),
            binds,
        ));
    }
    let latency_ms: i64 = group
        .iter()
        .map(|event| (now - event.created_at).num_milliseconds().max(0))
        .fold(0, i64::saturating_add);
    statements.push(batch::exec(
        "INSERT OR IGNORE INTO event_outbox_stats (\
            id, retries_total, suspensions_total, dead_letters_total, \
            dispatch_latency_ms_sum, dispatch_count, handler_latency_ms_sum, handler_count\
         ) SELECT 1, 0, 0, 0, 0, 0, 0, 0 WHERE TRUE",
        vec![],
    ));
    // Another dispatcher may have taken some of these events since they
    // were read, so only the ones still pending count, each with its
    // share of the group's latency. One whose subscriber list it froze
    // but did not finish stays pending: the rest of that list is still
    // owed, and the next pass resumes it.
    let ids = vec!["?"; group.len()].join(", ");
    let still_pending = format!(
        "(SELECT COUNT(*) FROM domain_events \
          WHERE id IN ({ids}) AND dispatch_state = 'pending' \
            AND dispatch_snapshot_json = '')"
    );
    let event_ids = || group.iter().map(|event| batch::text(&event.id));
    let mut counted: Vec<_> = event_ids().collect();
    counted.extend(event_ids());
    counted.push(batch::int(latency_ms));
    counted.push(batch::int(i64::try_from(group.len()).unwrap_or(i64::MAX)));
    statements.push(batch::exec(
        &format!(
            "UPDATE event_outbox_stats SET \
                dispatch_count = dispatch_count + {still_pending}, \
                dispatch_latency_ms_sum = dispatch_latency_ms_sum + {still_pending} * ? / ? \
             WHERE id = 1"
        ),
        counted,
    ));
    statements.push(batch::exec(
        &format!(
            "UPDATE domain_events SET dispatch_state = 'dispatched' \
             WHERE id IN ({ids}) AND dispatch_state = 'pending' \
                AND dispatch_snapshot_json = ''"
        ),
        event_ids().collect(),
    ));
    // The counter row last, as every batch locks it.
    if !inserts.is_empty() {
        statements.push(crate::store_support::bump(LiveTopic::Deliveries));
    }
    statements
}

impl LibraryStore {
    /// Undispatched outbox events, oldest first.
    ///
    /// # Arguments
    ///
    /// * `limit` - Most events to return; fewer come back when their
    ///   payloads would pass the adapter's result cap.
    ///
    /// # Returns
    ///
    /// The events, and whether more may be waiting behind them.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn undispatched_events(&self, limit: u64) -> Result<(Vec<UndispatchedEvent>, bool)> {
        let (rows, take) = shrink_on_large_result(limit, |take| async move {
            domain_events::Entity::find()
                .filter(domain_events::Column::DispatchState.eq(STATE_PENDING))
                .order_by_asc(domain_events::Column::CreatedAt)
                .order_by_asc(domain_events::Column::Id)
                .limit(take)
                .all(&self.db)
                .await
                .map_err(LibraryError::Orm)
        })
        .await?;
        let more = u64::try_from(rows.len()).unwrap_or(u64::MAX) >= take;
        let events = rows
            .into_iter()
            .map(|row| {
                let resuming = !row.dispatch_snapshot_json.trim().is_empty();
                Ok(UndispatchedEvent {
                    event: map_event(row)?,
                    resuming,
                })
            })
            .collect::<Result<_>>()?;
        Ok((events, more))
    }

    /// Creates the deliveries of many undispatched events and marks the
    /// events dispatched.
    ///
    /// Events go out in groups, each one atomic batch with one `INSERT` per
    /// distinct subscriber. A batch is idempotent (deliveries that exist are
    /// kept, dispatched events are left alone), so a retry after a lost
    /// reply is safe. Deliveries keep the order of `events`: each event's
    /// are stamped a microsecond after the previous event's.
    ///
    /// An event whose dispatch is being resumed, or with more subscribers
    /// than fit one batch, goes through
    /// [`Self::dispatch_event_deliveries`] instead.
    ///
    /// # Arguments
    ///
    /// * `events` - The events with their subscribers, oldest first.
    ///
    /// # Returns
    ///
    /// How many deliveries were created.
    ///
    /// # Errors
    ///
    /// Returns the first failed write; events before it stay dispatched.
    pub async fn dispatch_events(
        &self,
        events: &[(UndispatchedEvent, Vec<EventSubscriber>)],
    ) -> Result<u64> {
        let max_subscribers = self.dispatch_chunk_size().max(1);
        let max_events = usize::try_from(self.max_binds)
            .unwrap_or(usize::MAX)
            .saturating_sub(LEASE_FIXED_BINDS)
            .div_euclid(DISPATCH_BINDS_PER_EVENT)
            .max(1);
        let mut created = 0u64;
        let mut group: Vec<&DomainEventRecord> = Vec::new();
        let mut inserts: BTreeMap<(&str, i64), Vec<usize>> = BTreeMap::new();
        for (pending, subscribers) in events {
            let event = &pending.event;
            if pending.resuming || subscribers.len() > max_subscribers {
                created += self.dispatch_group(&group, &inserts).await?;
                group.clear();
                inserts.clear();
                created += u64::from(
                    self.dispatch_event_deliveries(
                        &event.id,
                        subscribers,
                        &format!("dispatch-{}", event.id),
                    )
                    .await?,
                );
                continue;
            }
            // Only the network class exists; a delivery of any other would
            // be rejected at its first claim.
            let wanted: Vec<(&str, i64)> = subscribers
                .iter()
                .filter(|sub| {
                    let class = sub.resource_class.trim();
                    !sub.plugin_id.trim().is_empty()
                        && (class.is_empty() || class == EVENT_RESOURCE_CLASS_NETWORK)
                })
                .map(|sub| (sub.plugin_id.trim(), sub.max_attempts_or_default()))
                .collect();
            let added = wanted
                .iter()
                .filter(|key| !inserts.contains_key(*key))
                .count();
            if group.len() >= max_events || inserts.len() + added > max_subscribers {
                created += self.dispatch_group(&group, &inserts).await?;
                group.clear();
                inserts.clear();
            }
            for key in wanted {
                inserts.entry(key).or_default().push(group.len());
            }
            group.push(event);
        }
        created += self.dispatch_group(&group, &inserts).await?;
        Ok(created)
    }

    /// Writes one group of [`Self::dispatch_events`] as one atomic batch, or
    /// as several where one request cannot hold it: many events that each go
    /// to many subscribers repeat every event id per subscriber.
    ///
    /// # Arguments
    ///
    /// * `group` - The events, oldest first.
    /// * `inserts` - Per subscriber and retry limit, the indexes in `group`
    ///   of the events it gets.
    ///
    /// # Returns
    ///
    /// How many deliveries were created.
    ///
    /// # Errors
    ///
    /// Returns the first failed batch's error; that batch and the ones after
    /// it write nothing.
    async fn dispatch_group(
        &self,
        group: &[&DomainEventRecord],
        inserts: &BTreeMap<(&str, i64), Vec<usize>>,
    ) -> Result<u64> {
        let mut created = 0u64;
        // Parts still to write, the oldest events last.
        let mut parts = vec![(0, group.len())];
        while let Some((start, end)) = parts.pop() {
            let part = &group[start..end];
            let inserts: BTreeMap<(&str, i64), Vec<usize>> = inserts
                .iter()
                .map(|(key, members)| {
                    let members = members.iter().filter(|index| (start..end).contains(*index));
                    (*key, members.map(|index| index - start).collect())
                })
                .filter(|(_, members): &(_, Vec<usize>)| !members.is_empty())
                .collect();
            let statements = match part {
                [] => continue,
                _ => dispatch_statements(part, &inserts),
            };
            if fits_one_request(self, &statements)? {
                let reply = Box::pin(self.execute_host_batch(batch::request(
                    &format!("events.dispatch:{}", Uuid::new_v4()),
                    statements,
                )))
                .await?;
                created += (0..inserts.len())
                    .map(|index| batch::rows_affected(&reply, index))
                    .sum::<u64>();
            } else if let [event] = part {
                // Its subscribers alone fill a request, so they are paged.
                let subscribers: Vec<EventSubscriber> = inserts
                    .keys()
                    .map(|(plugin_id, max_attempts)| EventSubscriber {
                        max_attempts: u32::try_from(*max_attempts).ok(),
                        ..EventSubscriber::plugin(*plugin_id)
                    })
                    .collect();
                let operation = format!("dispatch-{}", event.id);
                created += u64::from(
                    self.dispatch_event_deliveries(&event.id, &subscribers, &operation)
                        .await?,
                );
            } else {
                let middle = start + part.len() / 2;
                parts.push((middle, end));
                parts.push((start, middle));
            }
        }
        Ok(created)
    }

    /// Leases the ready deliveries of one host consumer together, with their
    /// events.
    ///
    /// A few requests serve the whole batch: the candidates, what holds
    /// their ordering keys back, their events, one lease write and one read
    /// back. Later deliveries of an ordering key join the batch when all
    /// earlier ones are in it (or are `held`), so a title's events are
    /// handed over together, oldest first.
    ///
    /// Meant for consumers that derive their state from the library as it is
    /// when they run, not from the order of events: two nodes that claim for
    /// the same consumer at the same moment can end up with neighbours of one
    /// ordering key. The batch is not counted against a per-plugin limit
    /// either; `limit` bounds it.
    ///
    /// # Arguments
    ///
    /// * `owner` - Lease owner, unique to this batch.
    /// * `lease_secs` - Lease length in seconds.
    /// * `consumer` - The consumer's catalog id.
    /// * `node_id` - This node, whose subscriptions the events must match;
    ///   empty skips the check.
    /// * `held` - Id of a delivery the caller already leased and handles in
    ///   the same batch, which therefore holds nothing back.
    /// * `limit` - Most deliveries to lease.
    ///
    /// # Returns
    ///
    /// The leased deliveries with their events, oldest first. Empty when
    /// nothing is ready.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read or the lease write fails.
    /// Deliveries whose read back failed are leased until `lease_secs` pass.
    pub async fn lease_ready_event_deliveries(
        &self,
        owner: &str,
        lease_secs: u64,
        consumer: &str,
        node_id: &str,
        held: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(DomainEventRecord, EventDeliveryRecord)>> {
        let room = usize::try_from(self.max_binds)
            .unwrap_or(usize::MAX)
            .saturating_sub(LEASE_FIXED_BINDS)
            .max(1);
        let limit = limit.min(room);
        let due = Utc::now().to_rfc3339();
        // Deliveries that hold a lane back and are not candidates
        // themselves: running ones, and those waiting for a retry.
        let mut waiting = Condition::any()
            .add(event_deliveries::Column::State.eq(STATE_RUNNING))
            .add(event_deliveries::Column::RunAfter.gt(due.clone()));
        if let Some(held) = held {
            waiting = Condition::all()
                .add(waiting)
                .add(event_deliveries::Column::Id.ne(held));
        }
        let mut page = claim_page_size();
        let mut cursor: Option<(String, String)> = None;
        let mut catalog = NodeCatalog::default();
        let mut skipped = FifoBarriers::default();
        let mut chosen: Vec<(String, DomainEventRecord)> = Vec::new();
        while chosen.len() < limit {
            let mut query = event_deliveries::Entity::find()
                .filter(event_deliveries::Column::State.eq(STATE_PENDING))
                .filter(event_deliveries::Column::RunAfter.lte(due.clone()))
                .filter(event_deliveries::Column::PluginId.eq(consumer))
                .filter(event_deliveries::Column::ResourceClass.eq(EVENT_RESOURCE_CLASS_NETWORK));
            if let Some((created_at, id)) = &cursor {
                query = query.filter(claim_keyset_after(created_at, id));
            }
            let query = query
                .order_by_asc(event_deliveries::Column::CreatedAt)
                .order_by_asc(event_deliveries::Column::Id);
            let (candidates, fits) = shrink_on_large_result(page, |take| {
                let query = query.clone().limit(take);
                async move { query.all(&self.db).await.map_err(LibraryError::Orm) }
            })
            .await?;
            page = fits;
            let Some(last) = candidates.last() else {
                break;
            };
            cursor = Some((last.created_at.clone(), last.id.clone()));
            let exhausted = u64::try_from(candidates.len()).unwrap_or(u64::MAX) < page;
            let barriers = FifoBarriers::read(&self.db, &candidates, Some(waiting.clone())).await?;
            let mut ready = Vec::with_capacity(candidates.len());
            for model in candidates {
                if barriers.blocks(&model) || skipped.blocks(&model) {
                    skipped.hold_after(&model);
                } else {
                    ready.push(model);
                }
            }
            // One left out for want of room holds back what follows it, should
            // the next page still fill a place its neighbours gave up.
            for left_out in ready.drain(ready.len().min(limit - chosen.len())..) {
                skipped.hold_after(&left_out);
            }
            let event_ids: Vec<String> = ready.iter().map(|row| row.event_id.clone()).collect();
            let mut events: HashMap<String, DomainEventRecord> =
                crate::store::library_model::find_chunked::<domain_events::Entity, _>(
                    self,
                    &event_ids,
                    |part| {
                        domain_events::Entity::find()
                            .filter(domain_events::Column::Id.is_in(part.iter().cloned()))
                    },
                )
                .await?
                .into_iter()
                .map(|row| map_event(row).map(|event| (event.id.clone(), event)))
                .collect::<Result<_>>()?;
            for model in ready {
                let event = events.remove(&model.event_id);
                match event {
                    Some(event)
                        if !skipped.blocks(&model)
                            && (node_id.trim().is_empty()
                                || catalog.covers(&self.db, node_id, consumer, &event).await?) =>
                    {
                        chosen.push((model.id, event));
                    }
                    Some(_) | None => skipped.hold_after(&model),
                }
            }
            if exhausted {
                break;
            }
        }
        if chosen.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = chosen.iter().map(|(id, _)| id.clone()).collect();
        let leased = self.lease_deliveries(owner, lease_secs, &ids).await;
        // Read back even after a failure: the write may have committed and
        // only its reply been lost.
        let mut rows: HashMap<String, EventDeliveryRecord> =
            match (self.leased_deliveries(owner, &ids).await, leased) {
                (Ok(rows), Err(err)) if rows.is_empty() => return Err(err),
                (Err(_), Err(err)) | (Err(err), Ok(_)) => return Err(err),
                (Ok(rows), _) => rows.into_iter().map(|row| (row.id.clone(), row)).collect(),
            };
        Ok(chosen
            .into_iter()
            .filter_map(|(id, event)| rows.remove(&id).map(|row| (event, row)))
            .collect())
    }

    /// Leases those of `ids` that are still pending, in one write.
    ///
    /// # Errors
    ///
    /// Returns the write's error.
    async fn lease_deliveries(&self, owner: &str, lease_secs: u64, ids: &[String]) -> Result<u64> {
        let now = Utc::now();
        let expires =
            (now + Duration::seconds(i64::try_from(lease_secs).unwrap_or(60))).to_rfc3339();
        let update = event_deliveries::Entity::update_many()
            .col_expr(event_deliveries::Column::State, Expr::value(STATE_RUNNING))
            .col_expr(
                event_deliveries::Column::AttemptCount,
                Expr::cust(
                    "CASE WHEN resume_pending = 1 AND attempt_count > 0 \
                     THEN attempt_count ELSE attempt_count + 1 END",
                ),
            )
            .col_expr(event_deliveries::Column::ResumePending, Expr::value(0i64))
            .col_expr(
                event_deliveries::Column::LeaseOwner,
                Expr::value(Some(owner.to_string())),
            )
            .col_expr(
                event_deliveries::Column::LeaseExpiresAt,
                Expr::value(Some(expires)),
            )
            .col_expr(
                event_deliveries::Column::LeaseGeneration,
                Expr::cust("lease_generation + 1"),
            )
            .col_expr(
                event_deliveries::Column::UpdatedAt,
                Expr::value(now.to_rfc3339()),
            )
            .filter(event_deliveries::Column::Id.is_in(ids.to_vec()))
            .filter(event_deliveries::Column::State.eq(STATE_PENDING));
        self.exec_bumped(update, LiveTopic::Deliveries, Bump::Always)
            .await
    }

    /// The deliveries of `ids` that `owner` leases, tried again after a
    /// failure: the lease has committed, so a passing fault must not lose it.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when every try fails.
    async fn leased_deliveries(
        &self,
        owner: &str,
        ids: &[String],
    ) -> Result<Vec<EventDeliveryRecord>> {
        let read = || async {
            crate::store::library_model::find_chunked::<event_deliveries::Entity, _>(
                self,
                ids,
                |part| {
                    event_deliveries::Entity::find()
                        .filter(event_deliveries::Column::Id.is_in(part.iter().cloned()))
                        .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                        .filter(event_deliveries::Column::LeaseOwner.eq(owner))
                },
            )
            .await?
            .into_iter()
            .map(map_delivery)
            .collect::<Result<Vec<_>>>()
        };
        for pause in CLAIM_READ_BACK_PAUSES {
            match read().await {
                Ok(rows) => return Ok(rows),
                Err(err) => {
                    tracing::debug!(
                        error = %err,
                        "reading back a leased batch failed; trying again"
                    );
                    tokio::time::sleep(pause).await;
                }
            }
        }
        read().await
    }

    /// Marks many fenced deliveries `acked`, in one write.
    ///
    /// # Arguments
    ///
    /// * `fences` - The deliveries, each with the lease it was handled
    ///   under; one whose lease was lost since is left alone.
    ///
    /// # Returns
    ///
    /// How many deliveries were acked.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a write fails.
    pub async fn ack_event_deliveries(&self, fences: &[EventDeliveryFence]) -> Result<u64> {
        let per_write = usize::try_from(self.max_binds)
            .unwrap_or(usize::MAX)
            .saturating_sub(LEASE_FIXED_BINDS)
            .div_euclid(ACK_BINDS_PER_FENCE)
            .max(1);
        let mut acked = 0u64;
        for part in fences.chunks(per_write) {
            let mut leases: BTreeMap<(&str, i64), Vec<&str>> = BTreeMap::new();
            for fence in part {
                leases
                    .entry((fence.owner.as_str(), fence.generation))
                    .or_default()
                    .push(&fence.delivery_id);
            }
            let held = leases.into_iter().fold(
                Condition::any(),
                |any, ((owner, generation), delivery_ids)| {
                    any.add(
                        Condition::all()
                            .add(event_deliveries::Column::LeaseOwner.eq(owner))
                            .add(event_deliveries::Column::LeaseGeneration.eq(generation))
                            .add(event_deliveries::Column::Id.is_in(delivery_ids)),
                    )
                },
            );
            let update = event_deliveries::Entity::update_many()
                .col_expr(event_deliveries::Column::State, Expr::value(STATE_ACKED))
                .col_expr(
                    event_deliveries::Column::Outcome,
                    Expr::value(Some("ack".to_string())),
                )
                .col_expr(
                    event_deliveries::Column::ErrorMessage,
                    Expr::value(Option::<String>::None),
                )
                .col_expr(
                    event_deliveries::Column::LeaseOwner,
                    Expr::value(Option::<String>::None),
                )
                .col_expr(
                    event_deliveries::Column::LeaseExpiresAt,
                    Expr::value(Option::<String>::None),
                )
                .col_expr(event_deliveries::Column::UpdatedAt, Expr::value(now_str()))
                .filter(event_deliveries::Column::State.eq(STATE_RUNNING))
                .filter(held);
            acked += self
                .exec_bumped(update, LiveTopic::Deliveries, Bump::Always)
                .await?;
        }
        Ok(acked)
    }

    /// Finishes the wake pass of events no suspended delivery waits for.
    ///
    /// Only a delivery suspended on an event type can be woken, and most
    /// types have none, so one read and one write settle those events
    /// instead of a lease, two reads and a write for each.
    ///
    /// # Arguments
    ///
    /// * `candidates` - Events with `wake_pending`, whose wake lease is free.
    /// * `now` - The time the candidates were read at (RFC 3339).
    ///
    /// # Returns
    ///
    /// The candidates that still need a pass, and how many were finished.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read or the write fails.
    pub(super) async fn finish_unawaited_wakes(
        &self,
        candidates: Vec<WakeCandidate>,
        now: &str,
    ) -> Result<(Vec<WakeCandidate>, u64)> {
        if candidates.is_empty() {
            return Ok((candidates, 0));
        }
        let awaited: HashSet<String> = event_deliveries::Entity::find()
            .select_only()
            .column(event_deliveries::Column::WakeEventType)
            .distinct()
            .filter(event_deliveries::Column::State.eq(STATE_PENDING))
            .filter(event_deliveries::Column::WakeEventType.ne(""))
            .into_model::<AwaitedType>()
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| row.wake_event_type)
            .collect();
        let (wanted, unawaited): (Vec<_>, Vec<_>) = candidates
            .into_iter()
            .partition(|event| awaited.contains(&event.event_type));
        let ids: Vec<String> = unawaited.into_iter().map(|event| event.id).collect();
        let room = usize::try_from(self.max_binds)
            .unwrap_or(usize::MAX)
            .saturating_sub(LEASE_FIXED_BINDS)
            .max(1);
        let mut finished = 0u64;
        for part in ids.chunks(room) {
            finished += domain_events::Entity::update_many()
                .col_expr(domain_events::Column::WakePending, Expr::value(0i64))
                .col_expr(
                    domain_events::Column::WakeLeaseOwner,
                    Expr::value(Option::<String>::None),
                )
                .col_expr(
                    domain_events::Column::WakeLeaseExpiresAt,
                    Expr::value(Option::<String>::None),
                )
                .col_expr(
                    domain_events::Column::WakeCursorAt,
                    Expr::value(String::new()),
                )
                .col_expr(
                    domain_events::Column::WakeCursorId,
                    Expr::value(String::new()),
                )
                .filter(domain_events::Column::Id.is_in(part.to_vec()))
                .filter(domain_events::Column::WakePending.eq(1i64))
                .filter(wake_lease_free(now))
                .exec(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .rows_affected;
        }
        Ok((wanted, finished))
    }
}

/// An event whose wake pass is due, without its payload.
#[derive(Debug, FromQueryResult)]
pub(super) struct WakeCandidate {
    /// Event id.
    pub(super) id: String,
    /// Event type; empty for a queue message, which wakes nothing.
    pub(super) event_type: String,
}

/// An event type some suspended delivery waits for.
#[derive(Debug, FromQueryResult)]
struct AwaitedType {
    /// The type.
    wake_event_type: String,
}

/// Matches events whose wake lease nobody holds at `now` (RFC 3339).
pub(super) fn wake_lease_free(now: &str) -> Condition {
    Condition::any()
        .add(domain_events::Column::WakeLeaseExpiresAt.is_null())
        .add(domain_events::Column::WakeLeaseExpiresAt.eq(""))
        .add(domain_events::Column::WakeLeaseExpiresAt.lte(now))
}
