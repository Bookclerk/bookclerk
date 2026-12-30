//! Host-served `NOTIFY` binding: a plugin raises the notification types it
//! declared and the host routes them, and a notifier reports what became of
//! the messages it sent.
//!
//! The plugin names only the type, the labelled values and the optional
//! link, group, alert and patron. The host stamps everything else: the type
//! is qualified as `<plugin id>:<type>`, the title and audience come from
//! the manifest's `[[notifications.types]]` row, the body is the fields one
//! per line, and the source is the plugin id. A patron-audience raise must
//! name a patron who holds the store account the invocation is scoped to,
//! so a plugin can only notify the people whose account it is working for;
//! an invocation without an account (the operator's) cannot raise one.
//! Only types the operator approved (`notify:<type>`) are raised, and raises
//! are rate-limited per plugin ([`RAISES_PER_MINUTE`]).
//!
//! Delivery reports are bound to the deployed instance the session runs
//! (the guest never names one), so a report can only touch messages that
//! instance sent. A notifier reports only the kinds its manifest lists in
//! `[notifier].delivery_reports`, at most [`REPORT_CALLS_PER_MINUTE`] calls
//! a minute.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_control_plane::PluginInstanceId;
use bookclerk_library::notifications::{
    fields_text, qualified_plugin_type, NewNotification, ReportEffect,
};
use bookclerk_library::{LibraryError, LibraryStore, NotifyQueueLimits};
use bookclerk_plugin_abi::notifications::{check_raise_params, check_report_params};
use bookclerk_plugin_abi::{
    Invocation, NotificationAudience, NotificationRaiser, NotificationSeverity, NotifyRaiseParams,
    NotifyRaised, NotifyReportKind, NotifyReportParams, NotifyReported, PluginError,
};

use crate::call_window::{CallWindow, MeteredBinding};
use crate::consent::PluginGrant;
use crate::PluginManifest;

/// Plugin ABI result (the wire error the guest receives).
type Result<T> = std::result::Result<T, PluginError>;

/// Raises one plugin may make in a rolling minute, over all its sessions.
pub const RAISES_PER_MINUTE: usize = 30;

/// Report calls one plugin may make in a rolling minute, over all its
/// sessions. Each carries up to `maxNotifyReports` reports.
pub const REPORT_CALLS_PER_MINUTE: usize = 60;

/// What the manifest declares about one type.
#[derive(Debug, Clone)]
struct DeclaredType {
    /// Who it is for.
    audience: NotificationAudience,
    /// Default severity.
    severity: NotificationSeverity,
    /// Title shown on every notification of the type.
    title: String,
}

/// Host-owned facts a session needs to hand a guest a `NOTIFY` binding.
#[derive(Clone)]
pub struct NotifyOutbox {
    /// Library the notifications are routed in.
    store: LibraryStore,
    /// Manifest plugin id: qualifies the types and is the source.
    plugin_id: String,
    /// Canonical plugin key the store accounts are keyed by.
    plugin_key: String,
    /// Declared and approved types by unqualified id.
    types: Arc<BTreeMap<String, DeclaredType>>,
    /// Deployed instance the session runs, whose messages its reports are
    /// about; `None` for a session without one, which cannot report.
    instance_id: Option<PluginInstanceId>,
    /// Report kinds the manifest declares; empty for a plugin that makes
    /// none.
    reports: Arc<BTreeSet<&'static str>>,
    /// Queue limits the send jobs are admitted under.
    limits: NotifyQueueLimits,
    /// Raise times shared by every open of the session, and by every session
    /// of the plugin once [`Self::sharing_calls`] was asked.
    window: CallWindow,
    /// Report call times, shared as [`Self::window`] is.
    report_window: CallWindow,
}

impl NotifyOutbox {
    /// Builds the hook over the declared types the grant approves and the
    /// delivery reports a notifier declares, or `None` when there are neither
    /// (the guest then sees no `NOTIFY` binding).
    ///
    /// # Arguments
    ///
    /// * `store` - The library notifications are routed in.
    /// * `plugin_key` - Canonical plugin key (the store accounts' key).
    /// * `manifest` - The plugin's manifest.
    /// * `grant` - The covering operator grant.
    /// * `instance_id` - The deployed instance the session runs, when it is
    ///   one.
    /// * `limits` - The `[jobs]` queue limits.
    #[must_use]
    pub fn new(
        store: LibraryStore,
        plugin_key: &str,
        manifest: &PluginManifest,
        grant: &PluginGrant,
        instance_id: Option<PluginInstanceId>,
        limits: NotifyQueueLimits,
    ) -> Option<Self> {
        let types: BTreeMap<String, DeclaredType> = manifest
            .notifications
            .types
            .iter()
            .filter(|t| grant.allows_notify_type(&t.id))
            .map(|t| {
                (
                    t.id.clone(),
                    DeclaredType {
                        audience: t.audience,
                        severity: t.severity,
                        title: t.title.clone(),
                    },
                )
            })
            .collect();
        let reports: BTreeSet<&'static str> = manifest
            .notifier
            .iter()
            .flat_map(|notifier| &notifier.delivery_reports)
            .map(|kind| kind.wire_name())
            .collect();
        if types.is_empty() && (reports.is_empty() || instance_id.is_none()) {
            return None;
        }
        Some(Self {
            store,
            plugin_id: manifest.id.clone(),
            plugin_key: plugin_key.to_string(),
            types: Arc::new(types),
            instance_id,
            reports: Arc::new(reports),
            limits,
            window: CallWindow::new(RAISES_PER_MINUTE),
            report_window: CallWindow::new(REPORT_CALLS_PER_MINUTE),
        })
    }

    /// Counts the raises and report calls with every other session of the
    /// plugin on this computer, so opening more sessions raises and reports
    /// no more.
    #[must_use]
    pub(crate) fn sharing_calls(mut self) -> Self {
        self.window =
            CallWindow::of_plugin(&self.plugin_key, MeteredBinding::Notify, RAISES_PER_MINUTE);
        self.report_window = CallWindow::of_plugin(
            &self.plugin_key,
            MeteredBinding::NotifyReport,
            REPORT_CALLS_PER_MINUTE,
        );
        self
    }

    /// Raiser bound to one `PluginWorker.open` invocation (its account
    /// scope decides which patrons it may notify).
    #[must_use]
    pub fn raiser(&self, invocation: &Invocation) -> OutboxNotificationRaiser {
        OutboxNotificationRaiser {
            outbox: self.clone(),
            account_id: invocation.account_id.clone(),
        }
    }
}

/// [`NotificationRaiser`] server for one invocation.
pub struct OutboxNotificationRaiser {
    /// The session's hook.
    outbox: NotifyOutbox,
    /// `Invocation.accountId`; empty for an operator invocation.
    account_id: String,
}

impl OutboxNotificationRaiser {
    /// Checks `params` and builds the notification the router accepts.
    ///
    /// # Errors
    ///
    /// * `invalid_params` for a raise the message rules refuse, a type the
    ///   manifest does not declare or the operator did not approve, or a patron that does not match the
    ///   type's audience.
    /// * `forbidden` for a patron outside the invocation's account scope.
    async fn notification(&self, params: NotifyRaiseParams) -> Result<NewNotification> {
        check_raise_params(&params).map_err(|err| PluginError::invalid_params(err.to_string()))?;
        let declared = self
            .outbox
            .types
            .get(&params.notification_type)
            .ok_or_else(|| {
                PluginError::invalid_params(format!(
                    "notification type `{}` is not declared in [[notifications.types]] or not \
                     approved",
                    params.notification_type
                ))
            })?;
        let patron_text = params.patron_id.as_deref().filter(|p| !p.is_empty());
        let patron = match (declared.audience, patron_text) {
            (NotificationAudience::Patron, Some(text)) => Some(self.patron_in_scope(text).await?),
            (NotificationAudience::Patron, None) => {
                return Err(PluginError::invalid_params(
                    "a patron notification names its patron",
                ));
            }
            (NotificationAudience::Operational | NotificationAudience::Account, None) => None,
            (NotificationAudience::Operational | NotificationAudience::Account, Some(_)) => {
                return Err(PluginError::invalid_params(
                    "only a patron notification names a patron",
                ));
            }
        };
        let text = fields_text(&params.fields);
        Ok(NewNotification {
            notification_type: qualified_plugin_type(
                &self.outbox.plugin_id,
                &params.notification_type,
            ),
            audience: declared.audience,
            severity: declared.severity,
            title: declared.title.clone(),
            text: if text.is_empty() {
                declared.title.clone()
            } else {
                text
            },
            link_path: params.link_path.filter(|p| !p.is_empty()),
            fields: params.fields,
            group_key: params.group_key.filter(|g| !g.is_empty()),
            alert_action: params.alert_action,
            alert_key: params.alert_key.filter(|k| !k.is_empty()),
            source: self.outbox.plugin_id.clone(),
            patron,
        })
    }

    /// The patron `text` names, when they hold the invocation's account.
    ///
    /// # Errors
    ///
    /// `forbidden` when the invocation has no account, the id is not a
    /// patron id, or the patron does not hold the account (the three answer
    /// alike so a plugin cannot probe for patrons); `unavailable` when the
    /// library cannot be read.
    async fn patron_in_scope(&self, text: &str) -> Result<i64> {
        let outside = || PluginError::forbidden("the patron is outside this invocation's accounts");
        let patron = bookclerk_plugin_abi::notifications::scoped_patron_id(&self.account_id, text)
            .ok_or_else(outside)?;
        let holds = self
            .outbox
            .store
            .user_holds_account(patron, &self.outbox.plugin_key, &self.account_id)
            .await
            .map_err(|err| PluginError::unavailable(format!("library: {err}")))?;
        if holds {
            Ok(patron)
        } else {
            Err(outside())
        }
    }

    /// Counts a raise against the session's window.
    ///
    /// # Errors
    ///
    /// `rate_limited` when the window is full.
    fn admit(&self) -> Result<()> {
        if self.outbox.window.admit() {
            Ok(())
        } else {
            Err(PluginError::rate_limited(
                format!("at most {RAISES_PER_MINUTE} notifications a minute"),
                None,
            ))
        }
    }
}

#[async_trait(?Send)]
impl NotificationRaiser for OutboxNotificationRaiser {
    async fn raise(&self, params: NotifyRaiseParams) -> Result<NotifyRaised> {
        // Count the raise first, so refused raises spend the budget too and
        // cannot drive unbounded scope lookups.
        self.admit()?;
        let notification = self.notification(params).await?;
        let routed = self
            .outbox
            .store
            .route_notification(&notification, self.outbox.limits)
            .await
            .map_err(|err| match err {
                LibraryError::Invalid(message) => PluginError::invalid_params(message),
                // The patron was checked; a vanished one answers like one
                // outside the scope.
                LibraryError::NotFound(_) => {
                    PluginError::forbidden("the patron is outside this invocation's accounts")
                }
                other => PluginError::unavailable(format!("library: {other}")),
            })?;
        Ok(NotifyRaised {
            notification_id: routed.notification_id,
        })
    }

    async fn report(&self, params: NotifyReportParams) -> Result<NotifyReported> {
        if !self.outbox.report_window.admit() {
            return Err(PluginError::rate_limited(
                format!("at most {REPORT_CALLS_PER_MINUTE} report calls a minute"),
                None,
            ));
        }
        check_report_params(&params).map_err(|err| PluginError::invalid_params(err.to_string()))?;
        let instance = self.outbox.instance_id.as_ref().ok_or_else(|| {
            PluginError::forbidden("only a deployed notifier instance reports deliveries")
        })?;
        // One undeclared kind refuses the call before any of it is applied.
        if let Some(kind) = params
            .reports
            .iter()
            .map(|report| report.kind)
            .find(|kind| !self.outbox.reports.contains(kind.wire_name()))
        {
            return Err(PluginError::forbidden(format!(
                "`{}` is not declared in [notifier].delivery_reports",
                kind.wire_name()
            )));
        }
        let mut reported = NotifyReported::default();
        for report in &params.reports {
            let effect = self
                .outbox
                .store
                .record_notify_report(instance.as_str(), report, chrono::Utc::now())
                .await
                .map_err(|err| PluginError::unavailable(format!("library: {err}")))?;
            match effect {
                ReportEffect::Recorded => reported.recorded += 1,
                ReportEffect::Ignored => reported.ignored += 1,
                ReportEffect::Unmatched => reported.unmatched.push(report.event_id.clone()),
            }
            if matches!(
                (effect, report.kind),
                (
                    ReportEffect::Recorded,
                    NotifyReportKind::Bounced | NotifyReportKind::Complaint
                )
            ) {
                tracing::info!(
                    notifier = instance.as_str(),
                    kind = report.kind.wire_name(),
                    code = report.code.as_deref().unwrap_or(""),
                    "a notifier's service reported an undelivered message"
                );
            }
        }
        Ok(reported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consent::consent_request_alias;

    /// The hook for the demo plugin declaring `types`, all approved.
    fn outbox(store: LibraryStore, types: &str) -> Option<NotifyOutbox> {
        let manifest = manifest(types);
        let grant = consent_request_alias(&manifest);
        NotifyOutbox::new(store, "demo", &manifest, &grant, None, LIMITS)
    }
    use bookclerk_plugin_abi::notifications::{SentMessage, WholeState};
    use bookclerk_plugin_abi::{NotificationField, NotifyDeliveryReport, PluginErrorCode};

    /// An empty in-memory library.
    async fn memory_store() -> LibraryStore {
        LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("memory store"),
        )
    }

    /// A plugin declaring one operational and one patron type.
    fn manifest(types: &str) -> PluginManifest {
        PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
{types}
"#
        ))
        .expect("manifest")
    }

    /// The two types the tests raise.
    const TYPES: &str = r#"
[[notifications.types]]
id = "sync_failed"
audience = "operational"
severity = "warning"
title = "Sync failed"

[[notifications.types]]
id = "new_episode"
audience = "patron"
title = "New episode"
"#;

    /// Queue limits with room.
    const LIMITS: NotifyQueueLimits = NotifyQueueLimits {
        max_pending: 1_000,
        max_attempts: 3,
    };

    /// An invocation scoped to `account`.
    fn invocation(account: &str) -> Invocation {
        Invocation {
            id: "inv-1".into(),
            account_id: account.into(),
            ..Invocation::default()
        }
    }

    /// A raise of `notification_type` with one field.
    fn raise(notification_type: &str, patron: Option<&str>) -> NotifyRaiseParams {
        NotifyRaiseParams {
            notification_type: notification_type.into(),
            fields: vec![NotificationField {
                name: "Feed".into(),
                value: "Daily".into(),
            }],
            patron_id: patron.map(str::to_string),
            ..NotifyRaiseParams::default()
        }
    }

    #[tokio::test]
    async fn no_declared_type_means_no_binding() {
        let store = memory_store().await;
        assert!(outbox(store, "").is_none());
    }

    #[tokio::test]
    async fn a_declared_type_is_stamped_by_the_host_and_stored() {
        let store = memory_store().await;
        let outbox = outbox(store.clone(), TYPES).expect("declared types");
        let raiser = outbox.raiser(&invocation(""));
        let raised = raiser
            .raise(raise("sync_failed", None))
            .await
            .expect("raised");
        let page = store.notify_deliveries(None, None, None, 10).await.unwrap();
        // Nothing routes the type yet, so it is stored without deliveries.
        assert!(page.items.is_empty());
        let built = raiser
            .notification(raise("sync_failed", None))
            .await
            .unwrap();
        assert_eq!(built.notification_type, "demo:sync_failed");
        assert_eq!(built.title, "Sync failed");
        assert_eq!(built.text, "Feed: Daily");
        assert_eq!(built.source, "demo");
        assert_eq!(built.severity, NotificationSeverity::Warning);
        assert!(!raised.notification_id.is_empty());
    }

    #[tokio::test]
    async fn undeclared_types_and_misplaced_patrons_are_refused() {
        let store = memory_store().await;
        let outbox = outbox(store, TYPES).unwrap();
        let raiser = outbox.raiser(&invocation("acct-1"));
        let err = raiser.raise(raise("other", None)).await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
        let err = raiser
            .raise(raise("sync_failed", Some("1")))
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
        let err = raiser.raise(raise("new_episode", None)).await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
    }

    #[tokio::test]
    async fn a_patron_outside_the_invocations_account_is_forbidden() {
        let store = memory_store().await;
        let outbox = outbox(store, TYPES).unwrap();
        // The operator's invocation has no account, so no patron is in scope.
        let err = outbox
            .raiser(&invocation(""))
            .raise(raise("new_episode", Some("1")))
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Forbidden);
        for patron in ["1", "not-a-number"] {
            let err = outbox
                .raiser(&invocation("acct-1"))
                .raise(raise("new_episode", Some(patron)))
                .await
                .unwrap_err();
            assert_eq!(err.code, PluginErrorCode::Forbidden, "{patron}");
        }
    }

    #[tokio::test]
    async fn raises_past_the_window_are_rate_limited() {
        let store = memory_store().await;
        let outbox = outbox(store, TYPES).unwrap();
        for _ in 0..RAISES_PER_MINUTE {
            outbox
                .raiser(&invocation(""))
                .raise(raise("sync_failed", None))
                .await
                .unwrap();
        }
        // Every open of the session shares one window.
        let err = outbox
            .raiser(&invocation(""))
            .raise(raise("sync_failed", None))
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::RateLimited);
    }

    /// Instance the reporting notifier is deployed as.
    const INSTANCE: &str = "3f1c2f0a-6f0e-4c55-9b0e-0d2f3f6f1a11";

    /// The hook of a deployed notifier declaring `delivery_reports`.
    fn notifier(store: LibraryStore, instance: Option<&str>) -> Option<NotifyOutbox> {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "mailer"
runtime = "native"
command = "./mailer"
entrypoints = ["notifier"]

[notifier]
destinations = ["channel"]
delivery_reports = ["bounced", "delivered"]

[capabilities.network]
mode = "deny"
"#,
        )
        .expect("manifest");
        let grant = consent_request_alias(&manifest);
        let instance = instance.map(|id| PluginInstanceId::parse(id).expect("instance id"));
        NotifyOutbox::new(store, "mailer", &manifest, &grant, instance, LIMITS)
    }

    /// One report that `kind` befell the message `sent-1`.
    fn report(event: &str, kind: NotifyReportKind) -> NotifyReportParams {
        NotifyReportParams {
            reports: vec![NotifyDeliveryReport {
                event_id: event.into(),
                kind,
                message: "sent-1".into(),
                ..NotifyDeliveryReport::default()
            }],
        }
    }

    /// A library whose instance `instance` sent the account mail `sent-1`.
    async fn sent_store(instance: &str) -> LibraryStore {
        let store = memory_store().await;
        let user = store
            .create_user(bookclerk_library::UserRole::Member, Some("Kim"), None)
            .await
            .unwrap()
            .id;
        let mail = store
            .queue_account_mail(
                bookclerk_library::notifications::AccountMailKind::Test,
                user,
                "kim@example.com",
                instance,
                LIMITS,
            )
            .await
            .unwrap();
        let sent = SentMessage {
            provider_id: Some("sent-1".into()),
            ..SentMessage::whole(WholeState::Accepted)
        };
        store
            .record_account_mail_sent(&mail, &sent, None)
            .await
            .unwrap();
        store
    }

    #[tokio::test]
    async fn a_notifier_reports_only_as_a_deployed_instance() {
        let store = memory_store().await;
        assert!(notifier(store.clone(), None).is_none());
        // One that raises has the binding, and still cannot report.
        let raiser = outbox(store, TYPES).unwrap().raiser(&invocation(""));
        let err = raiser
            .report(report("e-1", NotifyReportKind::Bounced))
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Forbidden);
    }

    #[tokio::test]
    async fn a_report_reaches_the_instances_own_message_once() {
        let store = sent_store(INSTANCE).await;
        let raiser = notifier(store, Some(INSTANCE))
            .unwrap()
            .raiser(&invocation(""));
        let bounced = report("e-1", NotifyReportKind::Bounced);
        let first = raiser.report(bounced.clone()).await.unwrap();
        assert_eq!((first.recorded, first.ignored), (1, 0));
        let again = raiser.report(bounced).await.unwrap();
        assert_eq!((again.recorded, again.ignored), (0, 1));
        assert!(again.unmatched.is_empty());
    }

    #[tokio::test]
    async fn a_report_never_reaches_another_instances_message() {
        let store = sent_store("other-instance").await;
        let raiser = notifier(store, Some(INSTANCE))
            .unwrap()
            .raiser(&invocation(""));
        let reported = raiser
            .report(report("e-1", NotifyReportKind::Bounced))
            .await
            .unwrap();
        assert_eq!(reported.recorded, 0);
        assert_eq!(reported.unmatched, vec!["e-1".to_string()]);
    }

    #[tokio::test]
    async fn undeclared_malformed_and_excess_reports_are_refused() {
        let store = sent_store(INSTANCE).await;
        let raiser = notifier(store, Some(INSTANCE))
            .unwrap()
            .raiser(&invocation(""));
        // One undeclared kind refuses the whole call.
        let mut mixed = report("e-1", NotifyReportKind::Bounced);
        mixed
            .reports
            .extend(report("e-2", NotifyReportKind::Complaint).reports);
        let err = raiser.report(mixed).await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Forbidden);
        let err = raiser
            .report(NotifyReportParams::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
        let accepted = raiser
            .report(report("e-1", NotifyReportKind::Bounced))
            .await
            .unwrap();
        assert_eq!(accepted.recorded, 1, "the refused call applied nothing");
        for _ in 3..REPORT_CALLS_PER_MINUTE {
            raiser
                .report(report("e-1", NotifyReportKind::Bounced))
                .await
                .unwrap();
        }
        let err = raiser
            .report(report("e-1", NotifyReportKind::Bounced))
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::RateLimited);
    }
}
