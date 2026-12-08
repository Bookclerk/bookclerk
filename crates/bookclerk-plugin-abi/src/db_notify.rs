//! Post-commit wake-up hints between processes that share a database
//! (`AdapterDatabaseSession.subscribe` / `awaitNotifications`, and
//! `AdapterExecuteRequest.commitNotices`).
//!
//! A host that writes the library asks the adapter, per request, to publish
//! a [`SubscriptionChannel`] when the request's transaction commits and one
//! of the listed statements changed a row ([`DbCommitNotice`]). Every other
//! host on the same database that [`subscribe`](crate::AdapterDatabaseSession::subscribe)d
//! to that channel hears it on its next `awaitNotifications`
//! ([`DbNotifications`]). PostgreSQL realizes this with `LISTEN`/`NOTIFY`.
//!
//! The hints are never messages: they fold together, they are lost when a
//! listener reconnects (the answer then says [`DbNotifications::resynced`]),
//! and a subscriber always re-reads the database it waits on.
//!
//! Everything here is sans-IO, so the fuzz target
//! `db_notifications_reply` and the host drive the same checks.

use crate::{PluginError, Result, StatementResult};

/// Longest [`SubscriptionChannel`], in bytes.
pub const MAX_SUBSCRIPTION_CHANNEL_BYTES: u32 = crate::plugin_capnp::MAX_SUBSCRIPTION_CHANNEL_BYTES;

/// Most channels one `subscribe` names, and so most channels one
/// [`DbNotifications`] answer may carry.
pub const MAX_SUBSCRIPTION_CHANNELS: u32 = crate::plugin_capnp::MAX_SUBSCRIPTION_CHANNELS;

/// Most [`DbCommitNotice`]s on one adapter execute request.
pub const MAX_COMMIT_NOTICES_PER_REQUEST: u32 = crate::plugin_capnp::MAX_COMMIT_NOTICES_PER_REQUEST;

/// Longest wait one `awaitNotifications` may ask for, in milliseconds.
pub const MAX_NOTIFICATION_WAIT_MS: u32 = crate::plugin_capnp::MAX_NOTIFICATION_WAIT_MS;

/// A validated subscription channel name: 1 to
/// [`MAX_SUBSCRIPTION_CHANNEL_BYTES`] bytes of `a`-`z`, `0`-`9` and `_`,
/// starting with a letter.
///
/// The restricted alphabet lets an adapter build an engine channel name
/// from it without quoting.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SubscriptionChannel(
    /// The name; always valid by construction.
    String,
);

impl SubscriptionChannel {
    /// Parses a channel name.
    ///
    /// # Errors
    ///
    /// `invalid_params` when `name` is empty, too long, starts with
    /// anything but `a`-`z`, or holds a byte outside `a`-`z`, `0`-`9`, `_`.
    pub fn parse(name: &str) -> Result<Self> {
        let max = usize::try_from(MAX_SUBSCRIPTION_CHANNEL_BYTES).unwrap_or(usize::MAX);
        let valid = !name.is_empty()
            && name.len() <= max
            && name.as_bytes()[0].is_ascii_lowercase()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if valid {
            Ok(Self(name.to_string()))
        } else {
            Err(PluginError::invalid_params(format!(
                "subscription channel must be 1-{max} bytes of a-z, 0-9 and _, starting with a letter"
            )))
        }
    }

    /// The channel name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SubscriptionChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Checks a `subscribe` channel list: 1 to [`MAX_SUBSCRIPTION_CHANNELS`]
/// names, no repeats.
///
/// # Errors
///
/// `invalid_params` when the list is empty, too long or repeats a name.
pub fn validate_subscribe_channels(channels: &[SubscriptionChannel]) -> Result<()> {
    let max = usize::try_from(MAX_SUBSCRIPTION_CHANNELS).unwrap_or(usize::MAX);
    if channels.is_empty() || channels.len() > max {
        return Err(PluginError::invalid_params(format!(
            "subscribe names 1-{max} channels, not {}",
            channels.len()
        )));
    }
    if has_repeats(channels) {
        return Err(PluginError::invalid_params(
            "subscribe names a channel twice",
        ));
    }
    Ok(())
}

/// Whether `channels` names one channel twice.
fn has_repeats(channels: &[SubscriptionChannel]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    channels.iter().any(|channel| !seen.insert(channel))
}

/// An opaque subscription id an adapter answered from `subscribe`, valid
/// only on the session that opened it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DbSubscriptionId(
    /// The adapter's id text.
    pub String,
);

impl DbSubscriptionId {
    /// The id text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One wake-up hint to publish when an execute request's transaction
/// commits (`DbCommitNotice` on the wire).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbCommitNotice {
    /// The channel to publish.
    pub channel: SubscriptionChannel,
    /// Zero-based indexes of the request's statements whose changed rows
    /// fire the hint.
    pub statements: Vec<u32>,
}

impl DbCommitNotice {
    /// Whether this hint fires for a transaction whose statements answered
    /// `results`: when a listed statement changed a row (reported rows
    /// affected, or returned a row). Indexes past `results` never fire.
    #[must_use]
    pub fn fires(&self, results: &[StatementResult]) -> bool {
        self.statements.iter().any(|&index| {
            usize::try_from(index)
                .ok()
                .and_then(|index| results.get(index))
                .is_some_and(|result| result.rows_affected > 0 || !result.rows.is_empty())
        })
    }
}

/// Checks a request's commit notices against its statement count: at most
/// [`MAX_COMMIT_NOTICES_PER_REQUEST`] notices, each with at least one
/// statement index, every index below `statement_count`, and no channel
/// twice.
///
/// # Errors
///
/// `invalid_params` naming the first problem.
pub fn validate_commit_notices(notices: &[DbCommitNotice], statement_count: usize) -> Result<()> {
    let max = usize::try_from(MAX_COMMIT_NOTICES_PER_REQUEST).unwrap_or(usize::MAX);
    if notices.len() > max {
        return Err(PluginError::invalid_params(format!(
            "at most {max} commit notices per request, not {}",
            notices.len()
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for notice in notices {
        if !seen.insert(&notice.channel) {
            return Err(PluginError::invalid_params(format!(
                "commit notice channel `{}` appears twice",
                notice.channel
            )));
        }
        if notice.statements.is_empty() {
            return Err(PluginError::invalid_params(format!(
                "commit notice `{}` lists no statements",
                notice.channel
            )));
        }
        if notice.statements.len() > statement_count
            || notice
                .statements
                .iter()
                .any(|&index| usize::try_from(index).map_or(true, |i| i >= statement_count))
        {
            return Err(PluginError::invalid_params(format!(
                "commit notice `{}` names a statement past the request's {statement_count}",
                notice.channel
            )));
        }
    }
    Ok(())
}

/// The channels of `notices` that fire for `results`, in notice order.
#[must_use]
pub fn fired_channels<'a>(
    notices: &'a [DbCommitNotice],
    results: &[StatementResult],
) -> Vec<&'a SubscriptionChannel> {
    notices
        .iter()
        .filter(|notice| notice.fires(results))
        .map(|notice| &notice.channel)
        .collect()
}

/// One `awaitNotifications` answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DbNotifications {
    /// Subscribed channels another process published since the previous
    /// answer, each at most once.
    pub channels: Vec<SubscriptionChannel>,
    /// The adapter may have missed hints since the previous answer; the
    /// subscriber re-reads everything it waits on.
    pub resynced: bool,
}

impl DbNotifications {
    /// Admits an adapter's answer for a subscription to `subscribed`: every
    /// channel is one of them, none appears twice.
    ///
    /// The adapter is a confined helper, so the host checks its answer
    /// before acting on it.
    ///
    /// # Errors
    ///
    /// `internal` when the answer names an unsubscribed channel or repeats
    /// one.
    pub fn admit(self, subscribed: &[SubscriptionChannel]) -> Result<Self> {
        if let Some(stray) = self
            .channels
            .iter()
            .find(|channel| !subscribed.contains(channel))
        {
            return Err(PluginError::internal(format!(
                "adapter answered a hint on unsubscribed channel `{stray}`"
            )));
        }
        if has_repeats(&self.channels) {
            return Err(PluginError::internal(
                "adapter answered a hint channel twice",
            ));
        }
        Ok(self)
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    fn ch(name: &str) -> SubscriptionChannel {
        SubscriptionChannel::parse(name).expect("valid channel")
    }

    fn changed(n: u64) -> StatementResult {
        StatementResult::from_affected(n)
    }

    #[test]
    fn channel_names_are_restricted() {
        for good in ["jobs", "a", "events_2", "a_b_c"] {
            assert_eq!(ch(good).as_str(), good);
        }
        let long = "a".repeat(33);
        for bad in [
            "",
            "Jobs",
            "1jobs",
            "_jobs",
            "jo-bs",
            "jobs ",
            "jöbs",
            long.as_str(),
        ] {
            assert!(SubscriptionChannel::parse(bad).is_err(), "{bad:?}");
        }
        assert!(SubscriptionChannel::parse(&"a".repeat(32)).is_ok());
    }

    #[test]
    fn subscribe_lists_are_bounded_and_distinct() {
        assert!(validate_subscribe_channels(&[]).is_err());
        assert!(validate_subscribe_channels(&[ch("jobs"), ch("jobs")]).is_err());
        let many: Vec<_> = (0..17).map(|i| ch(&format!("c{i}"))).collect();
        assert!(validate_subscribe_channels(&many).is_err());
        assert!(validate_subscribe_channels(&many[..16]).is_ok());
    }

    #[test]
    fn notices_fire_only_on_changed_listed_statements() {
        let notice = DbCommitNotice {
            channel: ch("jobs"),
            statements: vec![1, 7],
        };
        assert!(!notice.fires(&[changed(3), changed(0)]));
        assert!(notice.fires(&[changed(0), changed(1)]));
        let returned = StatementResult::from_rows(
            vec![crate::DbColumn {
                name: "id".into(),
                db_type: crate::DbType::Int64,
            }],
            vec![crate::DbRow {
                values: vec![crate::DbValue::Int64(1)],
            }],
        )
        .expect("row");
        assert!(notice.fires(&[changed(0), returned]));
        let notices = [
            notice.clone(),
            DbCommitNotice {
                channel: ch("events"),
                statements: vec![0],
            },
        ];
        let fired = fired_channels(&notices, &[changed(0), changed(2)]);
        assert_eq!(fired, vec![&ch("jobs")]);
    }

    #[test]
    fn notices_are_validated_against_the_request() {
        let ok = DbCommitNotice {
            channel: ch("jobs"),
            statements: vec![0, 1],
        };
        assert!(validate_commit_notices(std::slice::from_ref(&ok), 2).is_ok());
        assert!(validate_commit_notices(std::slice::from_ref(&ok), 1).is_err());
        assert!(validate_commit_notices(&[ok.clone(), ok.clone()], 2).is_err());
        let empty = DbCommitNotice {
            channel: ch("events"),
            statements: vec![],
        };
        assert!(validate_commit_notices(&[empty], 2).is_err());
        let many: Vec<_> = (0..17)
            .map(|i| DbCommitNotice {
                channel: ch(&format!("c{i}")),
                statements: vec![0],
            })
            .collect();
        assert!(validate_commit_notices(&many, 1).is_err());
    }

    #[test]
    fn answers_name_only_subscribed_channels_once() {
        let subscribed = [ch("jobs"), ch("events")];
        let fine = DbNotifications {
            channels: vec![ch("events")],
            resynced: true,
        };
        assert_eq!(fine.clone().admit(&subscribed).expect("admitted"), fine);
        assert!(DbNotifications {
            channels: vec![ch("links")],
            resynced: false,
        }
        .admit(&subscribed)
        .is_err());
        assert!(DbNotifications {
            channels: vec![ch("jobs"), ch("jobs")],
            resynced: false,
        }
        .admit(&subscribed)
        .is_err());
    }

    #[test]
    fn constants_match_the_schema() {
        assert_eq!(MAX_SUBSCRIPTION_CHANNEL_BYTES, 32);
        assert_eq!(MAX_SUBSCRIPTION_CHANNELS, 16);
        assert_eq!(MAX_COMMIT_NOTICES_PER_REQUEST, 16);
        assert_eq!(MAX_NOTIFICATION_WAIT_MS, 30_000);
    }
}
