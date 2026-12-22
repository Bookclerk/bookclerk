//! The hourly maintenance pass over one table's files: retention, the size
//! cap, merging small files and rolling old metrics up to hourly points.
//!
//! [`plan`] is sans-IO: given what the bucket lists, it says what to delete
//! and what to merge; the store carries the plan out. Several stores may
//! share one bucket, and passes may overlap, so every step is safe to run
//! twice or side by side:
//!
//! - A merge writes a new file that covers its writer's older files of the
//!   hour ([`crate::files::live_files`]); it deletes nothing itself. Two
//!   stores merging the same files write two covering files, under two
//!   keys, and the one with the higher sequence number (or later level)
//!   wins.
//! - Coverage cleanup deletes a covered file only in a pass that starts at least
//!   [`COVERED_GRACE_NS`] after an earlier pass's listing first showed it
//!   covered (so after the covering file was published), so a query that
//!   listed it before the covering file existed (queries end within 30
//!   seconds) has long finished reading it, even when one long pass runs
//!   straight into the next.
//! - Retention and the size cap delete by age and size alone, which every
//!   store computes the same way. They take no grace period, so they can
//!   delete a file a running query listed, and that query then fails. A
//!   merged file goes after the files it covers ([`Eviction`]), and only
//!   once they are gone: were it deleted first and one of them left
//!   behind, that one's rows would be read again.
//! - The size cap drops whole hours, which another store may be merging
//!   at that moment. A merge therefore looks at the hour once more after
//!   it wrote its file, and takes the file back when an input is gone;
//!   an eviction looks at the hour once more after its deletes, and
//!   deletes a merged file that covers what it deleted. Whichever wrote
//!   last sees the other, so an evicted hour does not come back.
//! - A listed object whose size differs from the length its key names is
//!   a write that stopped short (or one still under way). It takes no part
//!   in coverage, merges or the cap, and is deleted the same way (seen so
//!   by an earlier pass at least [`COVERED_GRACE_NS`] before), or once it
//!   passes retention. A file that was short and is now whole but covered
//!   starts its grace again: until that listing a query could read it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bookclerk_plugin_sdk::PluginError;
use datafusion::arrow::array::AsArray;
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::Int64Type;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::datasource::MemTable;
use datafusion::prelude::{SessionConfig, SessionContext};

use crate::files::{covered_first, live_files, FileName, Level, DAY_NS, HOUR_NS};
use crate::schema::Table;
use crate::settings::StoreSettings;

/// How long after an hour ends its files are merged, so late page-outs of
/// that hour usually land first (a later one is merged by a later pass).
pub const MERGE_AFTER_NS: i64 = 15 * 60 * 1_000_000_000;
/// Metric points older than this are rolled up to one point per hour.
pub const ROLLUP_AFTER_NS: i64 = 7 * DAY_NS;
/// Most compressed bytes one merge reads, so its decoded rows stay small
/// beside the store's memory; a bigger group stays as it is.
pub const MAX_MERGE_BYTES: u64 = 16 * 1024 * 1024;
/// How long after a pass's listing first shows a file covered (or short)
/// a later pass may delete it.
pub const COVERED_GRACE_NS: i64 = 10 * 60 * 1_000_000_000;
/// Keys found covered or short, with what they were and since when.
pub type Seen = BTreeMap<String, Noted>;

/// Why a file waits to be deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// A merged file covers it.
    Covered,
    /// Its size is not the one its key names, or it is a pending merge.
    Incomplete,
}

/// What a pass noted about a file it left for a later pass to delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Noted {
    /// Why it goes.
    pub reason: Reason,
    /// When a pass's listing first showed it so, for this reason without a
    /// break, in nanoseconds since the epoch.
    pub since_ns: i64,
}

/// Most merges one pass runs per table, so a backlog spreads over passes.
pub const MAX_MERGES_PER_PASS: usize = 8;

/// One file the bucket listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its key.
    pub key: String,
    /// What the key says.
    pub name: FileName,
    /// Its size in bytes.
    pub size: u64,
}

/// One merge to run: these files of one writer and hour become one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// The level of the file it writes.
    pub level: Level,
    /// The writer whose files it merges, and of the new file.
    pub writer: u64,
    /// The new file's sequence number: the highest it covers.
    pub seq: u64,
    /// The start of the hour, in nanoseconds.
    pub hour_ns: i64,
    /// The keys it reads, oldest sequence first.
    pub keys: Vec<String>,
}

/// Why files are deleted without a grace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// Their newest row is past the table's retention.
    Retention,
    /// They are of the oldest hours of a table past its size cap.
    Size,
}

/// One writer's files of one hour to delete now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Eviction {
    /// Which limit they passed.
    pub limit: Limit,
    /// The files, in the order to delete them: each after every file it
    /// covers. One that covers a file which could not be deleted stays, so
    /// the rows of that file are not read again.
    pub files: Vec<Listed>,
}

/// What one pass over a table does.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Keys to delete that no query reads: covered (or short) since a pass
    /// at least [`COVERED_GRACE_NS`] ago.
    pub delete: Vec<String>,
    /// Files past retention or the size cap, oldest hours first.
    pub evict: Vec<Eviction>,
    /// Keys covered or incomplete now and kept for now, with when a pass
    /// first saw them so.
    pub covered: Seen,
    /// Merges to run.
    pub merges: Vec<Merge>,
}

/// Plans one pass over `table`'s `listed` files at `now_ns`.
///
/// # Arguments
///
/// * `table` - The table the files hold.
/// * `listed` - Every file of the table the bucket lists.
/// * `now_ns` - The time now, in nanoseconds since the epoch.
/// * `settings` - Retention and size cap.
/// * `covered_before` - Keys the previous pass found covered or short, with
///   when a pass first did.
#[must_use]
pub fn plan(
    table: Table,
    listed: &[Listed],
    now_ns: i64,
    settings: &StoreSettings,
    covered_before: &Seen,
) -> Plan {
    let mut plan = Plan::default();
    // Delete what an earlier pass saw covered or short long enough ago;
    // note the rest, keeping when it was first seen.
    // A file seen for another reason before starts over: a short file no
    // query read is not one that was long covered.
    let settle = |plan: &mut Plan, key: &String, reason: Reason| {
        let since_ns = covered_before
            .get(key)
            .filter(|noted| noted.reason == reason)
            .map_or(now_ns, |noted| noted.since_ns);
        if now_ns.saturating_sub(since_ns) >= COVERED_GRACE_NS {
            plan.delete.push(key.clone());
        } else {
            plan.covered.insert(key.clone(), Noted { reason, since_ns });
        }
    };
    let days = i64::try_from(settings.retention_days(table)).unwrap_or(i64::MAX);
    let cutoff = now_ns.saturating_sub(days.saturating_mul(DAY_NS));
    let (old, kept): (Vec<&Listed>, Vec<&Listed>) =
        listed.iter().partition(|file| file.name.last_ns < cutoff);
    plan.evict = evictions(Limit::Retention, &old);
    let (kept, incomplete): (Vec<&Listed>, Vec<&Listed>) = kept
        .into_iter()
        .partition(|file| file.name.is_complete(file.size));
    for file in incomplete {
        settle(&mut plan, &file.key, Reason::Incomplete);
    }

    // Oldest hours go first until the table fits its cap.
    let mut kept: Vec<&Listed> = kept;
    if let Some(cap) = settings.max_bytes(table) {
        // Files a merged file covers hold the same rows again until a later
        // pass deletes them, so only live files count toward the cap.
        let names: Vec<FileName> = kept.iter().map(|file| file.name.clone()).collect();
        let live: BTreeSet<&str> = live_files(&names)
            .live
            .into_iter()
            .map(|index| kept[index].key.as_str())
            .collect();
        let live_size = |file: &Listed| {
            if live.contains(file.key.as_str()) {
                file.size
            } else {
                0
            }
        };
        let mut total: u64 = kept.iter().map(|file| live_size(file)).sum();
        let mut hours: BTreeMap<i64, Vec<&Listed>> = BTreeMap::new();
        for file in &kept {
            hours.entry(file.name.hour_ns()).or_default().push(file);
        }
        let mut dropped = BTreeSet::new();
        for (hour, files) in &hours {
            if total <= cap {
                break;
            }
            for file in files {
                total = total.saturating_sub(live_size(file));
            }
            plan.evict.extend(evictions(Limit::Size, files));
            dropped.insert(*hour);
        }
        kept.retain(|file| !dropped.contains(&file.name.hour_ns()));
    }

    let names: Vec<FileName> = kept.iter().map(|file| file.name.clone()).collect();
    let coverage = live_files(&names);
    for index in coverage.covered {
        settle(&mut plan, &kept[index].key, Reason::Covered);
    }

    let mut groups: BTreeMap<(i64, u64), Vec<&Listed>> = BTreeMap::new();
    for index in coverage.live {
        let file = kept[index];
        groups
            .entry((file.name.hour_ns(), file.name.writer))
            .or_default()
            .push(file);
    }
    let mut candidates = Vec::new();
    for ((hour_ns, writer), mut files) in groups {
        let hour_end = hour_ns.saturating_add(HOUR_NS);
        if hour_end.saturating_add(MERGE_AFTER_NS) > now_ns {
            continue;
        }
        let rollup = table == Table::Metrics && hour_end <= now_ns.saturating_sub(ROLLUP_AFTER_NS);
        let level = if rollup {
            Level::Hourly
        } else {
            Level::Compacted
        };
        let needed = if rollup {
            files.iter().any(|file| file.name.level != Level::Hourly)
        } else {
            files.len() > 1
        };
        let bytes: u64 = files.iter().map(|file| file.size).sum();
        if !needed || bytes > MAX_MERGE_BYTES {
            continue;
        }
        files.sort_by_key(|file| (file.name.seq, file.name.level));
        let seq = files.iter().map(|file| file.name.seq).max().unwrap_or(0);
        candidates.push(Merge {
            level,
            writer,
            seq,
            hour_ns,
            keys: files.iter().map(|file| file.key.clone()).collect(),
        });
    }
    // A pass runs at most MAX_MERGES_PER_PASS merges. With more waiting,
    // each hour starts at another place in the list, so groups that keep
    // failing (a file that won't read, rows past the decode budget) cannot
    // hold every slot pass after pass.
    if candidates.len() > MAX_MERGES_PER_PASS {
        let turn = u64::try_from(now_ns.div_euclid(HOUR_NS)).unwrap_or(0);
        let len = u64::try_from(candidates.len()).unwrap_or(1);
        let start = usize::try_from(turn % len).unwrap_or(0);
        candidates.rotate_left(start);
        candidates.truncate(MAX_MERGES_PER_PASS);
    }
    plan.merges = candidates;
    plan
}

/// Groups `files` by hour and writer, oldest hour first, each group in the
/// order to delete it.
fn evictions(limit: Limit, files: &[&Listed]) -> Vec<Eviction> {
    let mut groups: BTreeMap<(i64, u64), Vec<Listed>> = BTreeMap::new();
    for file in files {
        groups
            .entry((file.name.hour_ns(), file.name.writer))
            .or_default()
            .push((*file).clone());
    }
    groups
        .into_values()
        .map(|mut files| {
            files.sort_by(|a, b| covered_first(&a.name, &b.name));
            Eviction { limit, files }
        })
        .collect()
}

/// The columns that tell one metric series from another: what the rollup
/// groups its points by.
macro_rules! series {
    () => {
        "name, unit, kind, monotonic, temporality, scope, service, node, plugin, attributes"
    };
}

/// The points one row stands for when a gauge's mean weighs it: its count,
/// one without a count, none (null) without a value.
macro_rules! gauge_weight {
    () => {
        "CASE WHEN value IS NOT NULL THEN coalesce(count, CAST(1 AS BIGINT UNSIGNED)) END"
    };
}

/// The SQL that counts the series whose rolled-up count would pass
/// `u64::MAX`, which the engine's own sum would wrap. It adds up exactly
/// what [`ROLLUP_SQL`] does, per series: a gauge's weights and a delta
/// series' counts. A cumulative series keeps its last count, so its counts
/// are never added.
const OVERFLOW_SQL: &str = concat!(
    "SELECT count(*) FROM (SELECT sum(CAST(CASE \
        WHEN kind = 'gauge' THEN ",
    gauge_weight!(),
    " WHEN temporality = 'delta' THEN count END AS DECIMAL(20, 0))) AS points \
      FROM metrics GROUP BY ",
    series!(),
    ") WHERE points > 18446744073709551615"
);

/// The SQL that rolls one hour of metric points up to one point per
/// series: the last point of a cumulative series, the sums of a delta
/// series, and a gauge's mean with its least and greatest value and the
/// number of points. A cumulative series keeps its last point's start
/// time too, so a reset inside the hour stays visible. A gauge point
/// already rolled up carries its count, least and greatest value, so
/// rolling an hour up again (after a late file) weighs it by its count and
/// keeps its extremes. The mean adds each value times its share of the
/// series' weight, so finite values don't overflow on the way, and is held
/// between the least and greatest value, which rounding at the edge of the
/// `f64` range could otherwise push it past. At the other edge a share of
/// a tiny value would round to zero before the shares are added, so a
/// series whose values are all below 2^-500 is averaged 2^500 times larger
/// and scaled back once, at the end; both powers of two are exact.
const ROLLUP_SQL: &str = concat!(
    "SELECT \
    max(time) AS time, \
    CASE WHEN kind = 'gauge' OR temporality = 'delta' THEN min(start_time) \
         ELSE last_value(start_time ORDER BY time) END AS start_time, \
    name, unit, kind, \
    CASE WHEN kind = 'gauge' \
         THEN least(greatest(sum(weighted) / min(scale), min(coalesce(min, value))), \
                    max(coalesce(max, value))) \
         WHEN temporality = 'delta' THEN sum(value) \
         ELSE last_value(value ORDER BY time) END AS value, \
    CASE WHEN kind = 'gauge' THEN sum(weight) \
         WHEN temporality = 'delta' THEN sum(count) \
         ELSE last_value(count ORDER BY time) END AS count, \
    CASE WHEN kind = 'gauge' THEN min(coalesce(min, value)) \
         WHEN temporality = 'delta' THEN min(min) \
         ELSE last_value(min ORDER BY time) END AS min, \
    CASE WHEN kind = 'gauge' THEN max(coalesce(max, value)) \
         WHEN temporality = 'delta' THEN max(max) \
         ELSE last_value(max ORDER BY time) END AS max, \
    monotonic, temporality, scope, service, node, plugin, attributes \
    FROM (SELECT *, \
            (value * scale) * (CAST(weight AS DOUBLE) \
                / sum(CAST(weight AS DOUBLE)) OVER (PARTITION BY ",
    series!(),
    ")) AS weighted \
          FROM (SELECT *, ",
    gauge_weight!(),
    " AS weight, \
                CASE WHEN max(abs(value)) OVER (PARTITION BY ",
    series!(),
    ") < 3.054936363499605e-151 \
                     THEN 3.2733906078961419e150 ELSE 1.0 END AS scale \
              FROM metrics)) \
    GROUP BY ",
    series!()
);

/// Rolls metric `batches` of one hour up to one point per series.
///
/// # Errors
///
/// `internal` when the engine fails or answers columns that are not the
/// metrics table's, and when one series' point counts add up past
/// `u64::MAX` (a sum the rolled point could not hold, which the engine
/// would wrap): the merge then fails and the raw files stay.
pub async fn rollup_metrics(batches: Vec<RecordBatch>) -> Result<RecordBatch, PluginError> {
    let schema = Table::Metrics.schema();
    let ctx = SessionContext::new_with_config(SessionConfig::new().with_target_partitions(1));
    let provider = MemTable::try_new(Arc::clone(&schema), vec![batches])
        .map_err(|err| PluginError::internal(err.to_string()))?;
    ctx.register_table("metrics", Arc::new(provider))
        .map_err(|err| PluginError::internal(err.to_string()))?;
    check_counts_fit(&ctx).await?;
    let rolled = ctx
        .sql(ROLLUP_SQL)
        .await
        .map_err(|err| PluginError::internal(err.to_string()))?
        .collect()
        .await
        .map_err(|err| PluginError::internal(err.to_string()))?;
    let mut out = Vec::with_capacity(rolled.len());
    for batch in rolled {
        if batch.num_columns() != schema.fields().len() {
            return Err(PluginError::internal("the rollup answered other columns"));
        }
        let columns = batch
            .columns()
            .iter()
            .zip(schema.fields())
            .map(|(column, field)| cast(column, field.data_type()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| PluginError::internal(err.to_string()))?;
        out.push(
            RecordBatch::try_new(Arc::clone(&schema), columns)
                .map_err(|err| PluginError::internal(err.to_string()))?,
        );
    }
    datafusion::arrow::compute::concat_batches(&schema, &out)
        .map_err(|err| PluginError::internal(err.to_string()))
}

/// Refuses the hour registered as `metrics` in `ctx` when the point counts
/// of one of its series add up past `u64::MAX` ([`OVERFLOW_SQL`]).
///
/// # Errors
///
/// `internal` when a series' counts pass it or the engine fails.
async fn check_counts_fit(ctx: &SessionContext) -> Result<(), PluginError> {
    let counted = ctx
        .sql(OVERFLOW_SQL)
        .await
        .map_err(|err| PluginError::internal(err.to_string()))?
        .collect()
        .await
        .map_err(|err| PluginError::internal(err.to_string()))?;
    let past: i64 = counted
        .iter()
        .filter_map(|batch| batch.columns().first())
        .filter_map(|column| column.as_primitive_opt::<Int64Type>())
        .flat_map(|counts| counts.iter().flatten())
        .fold(0, i64::saturating_add);
    if past == 0 {
        Ok(())
    } else {
        Err(PluginError::internal(format!(
            "the point counts of {past} series add up past 2^64 in one hour; not rolled up"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::decode;
    use crate::decode::tests::metrics_request;
    use crate::files::{file_key, parse_key, HourRows};
    use datafusion::arrow::array::{Float64Array, StringArray, UInt64Array};
    use datafusion::arrow::datatypes::{Float64Type, UInt64Type};

    /// 2026-12-09T10:00:00Z in nanoseconds.
    const TEN: i64 = 1_796_810_400_000_000_000;

    /// The keys of `seen`.
    fn keys(seen: &Seen) -> Vec<String> {
        seen.keys().cloned().collect()
    }

    /// The keys `plan` evicts, in order.
    fn evicted(plan: &Plan) -> Vec<String> {
        plan.evict
            .iter()
            .flat_map(|group| group.files.iter().map(|file| file.key.clone()))
            .collect()
    }

    /// A listed file of `table` in hour `h` after [`TEN`].
    fn file(table: Table, h: i64, writer: u64, seq: u64, level: Level, size: u64) -> Listed {
        let hour_ns = TEN + h * HOUR_NS;
        let key = file_key(
            table,
            &HourRows {
                hour_ns,
                first_ns: hour_ns + 1,
                last_ns: hour_ns + 2,
                batch: RecordBatch::new_empty(table.schema()),
            },
            writer,
            seq,
            level,
            0xa,
            size,
        );
        let name = parse_key(&key).expect("parse");
        Listed { key, name, size }
    }

    #[test]
    fn plans_retention_caps_merges_and_late_deletes() {
        let settings = StoreSettings {
            logs_max_mib: 1,
            ..StoreSettings::default()
        };
        let mib = 1024 * 1024;
        let now = TEN + 10 * HOUR_NS;
        let listed = vec![
            file(Table::Logs, -24 * 8, 1, 1, Level::Raw, 10), // 0: past 7 days
            file(Table::Logs, 0, 1, 1, Level::Raw, mib),      // 1: oldest hour, over the cap
            file(Table::Logs, 1, 1, 1, Level::Raw, 10),       // 2: merges with 3
            file(Table::Logs, 1, 1, 2, Level::Raw, 10),       // 3
            file(Table::Logs, 1, 2, 5, Level::Raw, 10),       // 4: alone, no merge
            file(Table::Logs, 2, 1, 1, Level::Raw, 10),       // 5: covered by 6
            file(Table::Logs, 2, 1, 1, Level::Compacted, 10), // 6
            file(Table::Logs, 9, 1, 1, Level::Raw, 10),       // 7: hour not closed
            file(Table::Logs, 9, 1, 2, Level::Raw, 10),       // 8
        ];
        let first = plan(Table::Logs, &listed, now, &settings, &Seen::new());
        assert!(first.delete.is_empty(), "{:?}", first.delete);
        assert_eq!(
            evicted(&first),
            vec![listed[0].key.clone(), listed[1].key.clone()]
        );
        assert_eq!(
            first.evict.iter().map(|e| e.limit).collect::<Vec<_>>(),
            [Limit::Retention, Limit::Size]
        );
        assert_eq!(keys(&first.covered), [listed[5].key.clone()]);
        assert_eq!(
            first.merges,
            vec![Merge {
                level: Level::Compacted,
                writer: 1,
                seq: 2,
                hour_ns: TEN + HOUR_NS,
                keys: vec![listed[2].key.clone(), listed[3].key.clone()],
            }]
        );
        // Not yet: the grace counts from the listing that first showed it.
        let soon = plan(
            Table::Logs,
            &listed[2..],
            now + HOUR_NS / 60,
            &settings,
            &first.covered,
        );
        assert!(soon.delete.is_empty(), "{:?}", soon.delete);
        assert_eq!(soon.covered, first.covered, "first seen is kept");
        let later = now + COVERED_GRACE_NS;
        let second = plan(Table::Logs, &listed[2..], later, &settings, &soon.covered);
        assert_eq!(second.delete, vec![listed[5].key.clone()]);
        assert!(second.covered.is_empty());

        let uncapped = StoreSettings {
            logs_max_mib: 0,
            ..StoreSettings::default()
        };
        let all = plan(Table::Logs, &listed, now, &uncapped, &Seen::new());
        assert_eq!(evicted(&all), vec![listed[0].key.clone()]);
    }

    #[test]
    fn covered_files_do_not_count_toward_the_cap() {
        let settings = StoreSettings {
            logs_max_mib: 1,
            ..StoreSettings::default()
        };
        let six = 6 * 1024 * 1024 / 10;
        let now = TEN + 10 * HOUR_NS;
        let listed = vec![
            file(Table::Logs, 0, 1, 1, Level::Raw, six), // covered by the next
            file(Table::Logs, 0, 1, 1, Level::Compacted, six),
            file(Table::Logs, 1, 1, 1, Level::Raw, six / 2),
        ];
        let plan = plan(Table::Logs, &listed, now, &settings, &Seen::new());
        assert!(plan.delete.is_empty(), "{:?}", plan.delete);
        assert!(plan.evict.is_empty(), "{:?}", plan.evict);
        assert_eq!(keys(&plan.covered), [listed[0].key.clone()]);
    }

    #[test]
    fn an_evicted_hour_goes_covered_files_first() {
        let settings = StoreSettings {
            logs_max_mib: 1,
            ..StoreSettings::default()
        };
        let mib = 1024 * 1024;
        let listed = vec![
            file(Table::Logs, 0, 1, 2, Level::Compacted, mib),
            file(Table::Logs, 0, 2, 9, Level::Raw, 10),
            file(Table::Logs, 0, 1, 2, Level::Raw, mib),
            file(Table::Logs, 0, 1, 1, Level::Raw, mib),
            file(Table::Logs, 1, 1, 3, Level::Raw, 10),
        ];
        let now = TEN + 10 * HOUR_NS;
        let plan = plan(Table::Logs, &listed, now, &settings, &Seen::new());
        assert_eq!(
            evicted(&plan),
            [3, 2, 0, 1].map(|index: usize| listed[index].key.clone())
        );
        assert_eq!(plan.evict.len(), 2, "one group per writer");
        assert!(plan.covered.is_empty(), "nothing of the hour is left over");
    }

    #[test]
    fn a_file_noted_as_short_starts_its_grace_again_once_covered() {
        let settings = StoreSettings::default();
        let now = TEN + 10 * HOUR_NS;
        let whole = file(Table::Logs, 0, 1, 1, Level::Raw, 10);
        let mut short = whole.clone();
        short.size = 4;
        let first = plan(Table::Logs, &[short], now, &settings, &Seen::new());
        assert_eq!(first.covered[&whole.key].reason, Reason::Incomplete);
        // Whole now, and a merged file covers it: queries read it until
        // that file landed, so the time it was short does not count.
        let cover = file(Table::Logs, 0, 1, 1, Level::Compacted, 10);
        let later = now + COVERED_GRACE_NS;
        let listed = [whole.clone(), cover];
        let second = plan(Table::Logs, &listed, later, &settings, &first.covered);
        assert!(second.delete.is_empty(), "{:?}", second.delete);
        assert_eq!(
            second.covered[&whole.key],
            Noted {
                reason: Reason::Covered,
                since_ns: later
            }
        );
        let last = later + COVERED_GRACE_NS;
        let third = plan(Table::Logs, &listed, last, &settings, &second.covered);
        assert_eq!(third.delete, [whole.key]);
    }

    #[test]
    fn every_waiting_merge_gets_a_turn() {
        let settings = StoreSettings::default();
        let groups = i64::try_from(MAX_MERGES_PER_PASS).expect("count") + 2;
        let listed: Vec<Listed> = (0..groups)
            .flat_map(|h| {
                [
                    file(Table::Logs, h, 1, 1, Level::Raw, 10),
                    file(Table::Logs, h, 1, 2, Level::Raw, 10),
                ]
            })
            .collect();
        let mut seen = BTreeSet::new();
        for pass in 0..groups {
            let now = TEN + (groups + 1 + pass) * HOUR_NS;
            let planned = plan(Table::Logs, &listed, now, &settings, &Seen::new());
            assert_eq!(planned.merges.len(), MAX_MERGES_PER_PASS);
            seen.extend(planned.merges.iter().map(|merge| merge.hour_ns));
        }
        assert_eq!(seen.len(), usize::try_from(groups).expect("count"));
    }

    #[test]
    fn a_short_merged_file_covers_nothing_and_goes_on_the_second_pass() {
        let settings = StoreSettings::default();
        let now = TEN + 10 * HOUR_NS;
        let mut short = file(Table::Logs, 0, 1, 2, Level::Compacted, 50);
        short.size = 20;
        let listed = vec![
            file(Table::Logs, 0, 1, 1, Level::Raw, 10),
            file(Table::Logs, 0, 1, 2, Level::Raw, 10),
            short,
        ];
        let first = plan(Table::Logs, &listed, now, &settings, &Seen::new());
        assert!(first.delete.is_empty(), "{:?}", first.delete);
        assert_eq!(keys(&first.covered), [listed[2].key.clone()]);
        // The raw files are still live, so they merge again.
        assert_eq!(first.merges.len(), 1);
        assert_eq!(
            first.merges[0].keys,
            vec![listed[0].key.clone(), listed[1].key.clone()]
        );
        let later = now + COVERED_GRACE_NS;
        let second = plan(Table::Logs, &listed, later, &settings, &first.covered);
        assert_eq!(second.delete, vec![listed[2].key.clone()]);

        // One still being written when a pass looks, whole at the next,
        // stays.
        let whole = file(Table::Logs, 0, 1, 2, Level::Compacted, 50);
        let whole_later = plan(Table::Logs, &[whole], later, &settings, &first.covered);
        assert!(whole_later.delete.is_empty(), "{:?}", whole_later.delete);
        assert!(whole_later.evict.is_empty(), "{:?}", whole_later.evict);
    }

    #[test]
    fn old_metrics_roll_up_once_and_big_groups_wait() {
        let settings = StoreSettings::default();
        let now = TEN + 8 * DAY_NS;
        let listed = vec![
            file(Table::Metrics, 0, 1, 1, Level::Raw, 10), // rolls up alone
            file(Table::Metrics, 1, 1, 4, Level::Hourly, 10), // already hourly
            file(Table::Metrics, 2, 1, 1, Level::Raw, MAX_MERGE_BYTES), // too big
            file(Table::Metrics, 2, 1, 2, Level::Raw, 1),
            file(Table::Metrics, 24 * 7 + 5, 1, 1, Level::Raw, 1), // recent: compact
            file(Table::Metrics, 24 * 7 + 5, 1, 2, Level::Raw, 1),
        ];
        let plan = plan(Table::Metrics, &listed, now, &settings, &Seen::new());
        let levels: Vec<(Level, usize)> = plan
            .merges
            .iter()
            .map(|merge| (merge.level, merge.keys.len()))
            .collect();
        assert_eq!(levels, vec![(Level::Hourly, 1), (Level::Compacted, 2)]);
    }

    #[tokio::test]
    async fn rollup_keeps_one_point_per_series_and_hour() {
        let points =
            decode(Table::Metrics, &metrics_request(1_796_810_400_000_000_000)).expect("decode");
        let series = points.num_rows();
        let doubled = vec![points.clone(), points];
        let rolled = rollup_metrics(doubled).await.expect("rollup");
        assert_eq!(rolled.schema(), Table::Metrics.schema());
        assert!(rolled.num_rows() <= series && rolled.num_rows() > 0);
        let kinds = rolled
            .column_by_name("kind")
            .expect("kind")
            .as_string::<i32>();
        let values = rolled
            .column_by_name("value")
            .expect("value")
            .as_primitive::<Float64Type>();
        let counts = rolled
            .column_by_name("count")
            .expect("count")
            .as_primitive::<UInt64Type>();
        for row in 0..rolled.num_rows() {
            if kinds.value(row) == "gauge" {
                assert_eq!(counts.value(row), 2, "two gauge points averaged");
            }
        }
        let _: &Float64Array = values;
    }

    #[tokio::test]
    async fn counts_that_would_wrap_are_not_rolled_up() {
        let points =
            decode(Table::Metrics, &metrics_request(1_796_810_400_000_000_000)).expect("decode");
        let index = points.schema().index_of("count").expect("count");
        let mut columns = points.columns().to_vec();
        columns[index] = Arc::new(UInt64Array::from(vec![1_u64 << 63; points.num_rows()]));
        let huge = RecordBatch::try_new(points.schema(), columns).expect("batch");
        let refused = rollup_metrics(vec![huge.clone(), huge]).await;
        assert!(refused.is_err(), "2^63 + 2^63 does not fit, so no rollup");
    }

    /// One point of `points` per entry of `rows`: its kind, temporality,
    /// name, value and count.
    fn points_of(rows: &[(&str, &str, &str, f64, u64)]) -> RecordBatch {
        let points =
            decode(Table::Metrics, &metrics_request(1_796_810_400_000_000_000)).expect("decode");
        let picked = datafusion::arrow::array::UInt32Array::from(vec![0; rows.len()]);
        let points = datafusion::arrow::compute::take_record_batch(&points, &picked).expect("take");
        let mut columns = points.columns().to_vec();
        let mut set = |name: &str, column: datafusion::arrow::array::ArrayRef| {
            columns[points.schema().index_of(name).expect("column")] = column;
        };
        let text = |pick: fn(&(&str, &str, &str, f64, u64)) -> String| {
            Arc::new(
                rows.iter()
                    .map(|row| Some(pick(row)))
                    .collect::<StringArray>(),
            )
        };
        set("kind", text(|row| row.0.into()));
        set("temporality", text(|row| row.1.into()));
        set("name", text(|row| row.2.into()));
        let values = Float64Array::from_iter_values(rows.iter().map(|row| row.3));
        for name in ["value", "min", "max"] {
            set(name, Arc::new(values.clone()));
        }
        let counts = UInt64Array::from_iter_values(rows.iter().map(|row| row.4));
        set("count", Arc::new(counts));
        RecordBatch::try_new(points.schema(), columns).expect("batch")
    }

    #[tokio::test]
    async fn counts_are_checked_per_series_as_the_rollup_adds_them() {
        let half = 1_u64 << 63;
        // Two cumulative series keep their last count, and two gauges and
        // two delta series each add up only their own.
        let fits = points_of(&[
            ("histogram", "cumulative", "a", 1.0, half),
            ("histogram", "cumulative", "a", 1.0, half),
            ("histogram", "cumulative", "b", 1.0, half),
            ("histogram", "delta", "c", 1.0, half),
            ("histogram", "delta", "d", 1.0, half),
            ("gauge", "", "e", 1.0, half),
            ("gauge", "", "f", 1.0, half),
        ]);
        let rolled = rollup_metrics(vec![fits]).await.expect("rollup");
        assert_eq!(rolled.num_rows(), 6);
        let counts = rolled.column_by_name("count").expect("count");
        assert!(counts
            .as_primitive::<UInt64Type>()
            .iter()
            .all(|count| count == Some(half)));
        for (kind, temporality) in [("histogram", "delta"), ("gauge", "")] {
            let wraps = points_of(&[
                (kind, temporality, "a", 1.0, half),
                (kind, temporality, "a", 1.0, half),
            ]);
            let err = rollup_metrics(vec![wraps]).await.expect_err("wraps");
            assert!(err.message.contains("of 1 series"), "{}", err.message);
        }
    }

    #[tokio::test]
    async fn tiny_gauges_average_without_rounding_to_zero() {
        // The scale and its threshold are exact powers of two.
        assert_eq!("3.2733906078961419e150".parse(), Ok(2f64.powi(500)));
        assert_eq!("3.054936363499605e-151".parse(), Ok(2f64.powi(-500)));
        assert!(ROLLUP_SQL.contains("3.2733906078961419e150"));
        assert!(ROLLUP_SQL.contains("3.054936363499605e-151"));
        let least = f64::from_bits(1);
        let gauge = |value: f64| ("gauge", "", "tiny", value, 1);
        let twice = 2.0 * least;
        let tiny = points_of(&[gauge(least), gauge(twice), gauge(twice), gauge(twice)]);
        let rolled = rollup_metrics(vec![tiny]).await.expect("rollup");
        let values = rolled.column_by_name("value").expect("value");
        // 1.75 of the least value rounds to twice it.
        assert_eq!(values.as_primitive::<Float64Type>().value(0), twice);
    }

    #[tokio::test]
    async fn rolling_an_hour_up_again_keeps_counts_and_extremes() {
        let points =
            decode(Table::Metrics, &metrics_request(1_796_810_400_000_000_000)).expect("decode");
        // Distinct values, so a mean that weighed the rolled-up row like a
        // single point (7.5 here) cannot pass for the weighted one (6).
        let valued = |value: f64| {
            let mut columns = points.columns().to_vec();
            for name in ["value", "min", "max"] {
                let index = points.schema().index_of(name).expect("column");
                columns[index] = Arc::new(Float64Array::from(vec![value; points.num_rows()]));
            }
            RecordBatch::try_new(points.schema(), columns).expect("batch")
        };
        let once = rollup_metrics(vec![valued(2.0), valued(4.0)])
            .await
            .expect("rollup");
        let again = rollup_metrics(vec![once.clone(), valued(12.0)])
            .await
            .expect("rollup again");
        let column =
            |batch: &RecordBatch, name: &str| batch.column_by_name(name).expect("column").clone();
        let gauges = |batch: &RecordBatch| {
            let kinds = column(batch, "kind");
            let kinds = kinds.as_string::<i32>();
            let values = column(batch, "value");
            let counts = column(batch, "count");
            let mins = column(batch, "min");
            let maxes = column(batch, "max");
            (0..batch.num_rows())
                .filter(|&row| kinds.value(row) == "gauge")
                .map(|row| {
                    (
                        values.as_primitive::<Float64Type>().value(row),
                        counts.as_primitive::<UInt64Type>().value(row),
                        mins.as_primitive::<Float64Type>().value(row),
                        maxes.as_primitive::<Float64Type>().value(row),
                    )
                })
                .collect::<Vec<_>>()
        };
        let before = gauges(&once);
        let after = gauges(&again);
        assert!(!before.is_empty(), "the request holds a gauge");
        assert_eq!(before.len(), after.len());
        for ((value, count, min, max), (value2, count2, min2, max2)) in
            before.into_iter().zip(after)
        {
            assert_eq!(count, 2);
            assert!((value - 3.0).abs() < 1e-9, "{value}");
            assert_eq!((min, max), (2.0, 4.0));
            assert_eq!(count2, 3, "the late point joins the rolled-up count");
            assert!(
                (value2 - 6.0).abs() < 1e-9,
                "weighted mean, not 7.5: {value2}"
            );
            assert_eq!((min2, max2), (2.0, 12.0));
        }
    }

    #[tokio::test]
    async fn huge_gauges_average_without_overflowing() {
        let points =
            decode(Table::Metrics, &metrics_request(1_796_810_400_000_000_000)).expect("decode");
        let index = points.schema().index_of("value").expect("value");
        let mut columns = points.columns().to_vec();
        columns[index] = Arc::new(Float64Array::from(vec![f64::MAX; points.num_rows()]));
        let huge = RecordBatch::try_new(points.schema(), columns).expect("batch");
        // Eleven shares of the largest double add up past it by rounding.
        let rolled = rollup_metrics(vec![huge; 11]).await.expect("rollup");
        let kinds = rolled
            .column_by_name("kind")
            .expect("kind")
            .as_string::<i32>();
        let values = rolled
            .column_by_name("value")
            .expect("value")
            .as_primitive::<Float64Type>();
        let gauges: Vec<f64> = (0..rolled.num_rows())
            .filter(|&row| kinds.value(row) == "gauge")
            .map(|row| values.value(row))
            .collect();
        assert!(!gauges.is_empty());
        for value in gauges {
            assert_eq!(value, f64::MAX);
        }
    }
}
