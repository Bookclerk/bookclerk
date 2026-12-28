//! Tests for the alerts raised when a job fails for good.

use bookclerk_library::notifications::{DestinationKind, NewDestination, PatronOffer, Route};
use bookclerk_library::{EnqueueJobSpec, EnqueueOutcome, JobPayload, UserRole};
use bookclerk_plugin_abi::NotificationSeverity;

use super::*;

/// The storefront instance the test scans are pinned to.
const INSTANCE: &str = "libro-default";

/// The account the test scans read; no alert may name it.
const ACCOUNT: &str = "reader@example.net";

/// Queues a job of `kind`, claims nothing, and marks it `state`.
async fn job(library: &LibraryStore, kind: JobKind, state: JobState) -> String {
    use sea_orm::ConnectionTrait as _;

    let spec = EnqueueJobSpec {
        kind,
        payload: JobPayload {
            account: Some(ACCOUNT.into()),
            plugin_instance_id: Some(INSTANCE.into()),
            ..JobPayload::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending: 100,
        run_after: None,
    };
    let EnqueueOutcome::Created { id } = library.enqueue_job(spec).await.unwrap() else {
        panic!("the job was not queued");
    };
    library
        .db()
        .execute_unprepared(&format!(
            "UPDATE jobs SET state = '{}' WHERE id = '{id}'",
            state.as_str()
        ))
        .await
        .unwrap();
    id
}

/// Routes both alert types to one channel.
async fn route_alerts(library: &LibraryStore) {
    let channel = library
        .create_notify_destination(&NewDestination {
            plugin_instance_id: "discord-1".into(),
            kind: DestinationKind::Channel,
            user_id: None,
            label: "Ops".into(),
            address_json: String::new(),
        })
        .await
        .unwrap();
    for type_id in [
        JOB_FAILED_NOTIFICATION_TYPE,
        STORE_SIGN_IN_EXPIRED_NOTIFICATION_TYPE,
    ] {
        library
            .set_notify_routes(
                type_id,
                &[Route {
                    destination_id: channel.id.clone(),
                    min_severity: NotificationSeverity::Info,
                }],
            )
            .await
            .unwrap();
    }
}

/// The types of the deliveries made so far, newest first.
async fn raised(library: &LibraryStore) -> Vec<String> {
    library
        .notify_deliveries(None, None, None, 50)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|delivery| delivery.notification_type)
        .collect()
}

#[tokio::test]
async fn only_a_job_that_failed_for_good_raises_an_alert() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::test_support::test_state(&files).await;
    let failed = job(&library, JobKind::Scan, JobState::Failed).await;
    alert_failed_job(&state, &library, &failed, JobFailure::Other).await;
    assert!(raised(&library).await.is_empty(), "nothing is routed yet");

    route_alerts(&library).await;
    let waiting = job(&library, JobKind::Scan, JobState::Pending).await;
    let send = job(&library, JobKind::NotifySend, JobState::Failed).await;
    alert_lost_jobs(&state, &library, &[waiting, send, "gone".into()]).await;
    assert!(raised(&library).await.is_empty());

    alert_lost_jobs(&state, &library, &[failed.clone(), failed]).await;
    assert_eq!(raised(&library).await, [JOB_FAILED_NOTIFICATION_TYPE]);
}

#[tokio::test]
async fn a_scan_the_store_turned_away_asks_for_a_new_sign_in() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::test_support::test_state(&files).await;
    route_alerts(&library).await;
    let failed = job(&library, JobKind::Scan, JobState::Failed).await;
    let refused = JobFailure::of(
        &anyhow::Error::from(SourceError::Auth(format!("{ACCOUNT}: token expired")))
            .context("scan"),
    );
    assert_eq!(refused, JobFailure::SignInRefused);
    alert_failed_job(&state, &library, &failed, refused).await;
    assert_eq!(
        raised(&library).await,
        [STORE_SIGN_IN_EXPIRED_NOTIFICATION_TYPE]
    );

    let record = library.get_job(&failed).await.unwrap().unwrap();
    let alert = alert_for(&record, Some("Libro.fm"), refused).unwrap();
    assert_eq!(alert.title, "Libro.fm needs signing in again");
    assert_eq!(alert.link_path.as_deref(), Some("/accounts"));
    assert!(!format!("{alert:?}").contains("reader"), "{alert:?}");
}

#[tokio::test]
async fn an_alert_names_the_work_and_never_the_error() {
    let files = tempfile::tempdir().unwrap();
    let (_state, library) = crate::test_support::test_state(&files).await;
    let failed = job(&library, JobKind::Acquire, JobState::Failed).await;
    let mut record = library.get_job(&failed).await.unwrap().unwrap();
    // Only a scan says whether the account's sign-in still works.
    let err = anyhow::Error::from(SourceError::Auth(format!("{ACCOUNT}: no")));
    let alert = alert_for(&record, Some("Libro.fm"), JobFailure::of(&err)).unwrap();
    assert_eq!(alert.notification_type, JOB_FAILED_NOTIFICATION_TYPE);
    assert_eq!(alert.title, "A download failed");
    assert_eq!(alert.fields[0].value, "Libro.fm");
    assert!(!format!("{alert:?}").contains("reader"), "{alert:?}");

    record.payload.plugin_instance_id = None;
    assert!(alert_for(&record, None, JobFailure::Other)
        .unwrap()
        .fields
        .is_empty());
    for kind in JobKind::ALL {
        record.kind = kind;
        assert_eq!(
            alert_for(&record, None, JobFailure::Other).is_some(),
            !matches!(kind, JobKind::NotifySend | JobKind::Invalid),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn staff_alerts_reach_administrators_own_addresses_and_no_member() {
    let files = tempfile::tempdir().unwrap();
    let (state, library) = crate::test_support::test_state(&files).await;
    library
        .set_patron_offers(
            STAFF_ALERTS_NOTIFICATION_TYPE,
            &[PatronOffer {
                plugin_instance_id: "discord-1".into(),
                default_on: true,
                min_role: UserRole::Administrator,
            }],
        )
        .await
        .unwrap();
    let mut addresses = Vec::new();
    for role in [UserRole::Member, UserRole::Administrator] {
        let user = library
            .create_user(role, Some(role.as_str()), None)
            .await
            .unwrap();
        let address = library
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "discord-1".into(),
                kind: DestinationKind::Personal,
                user_id: Some(user.id),
                label: "Mine".into(),
                address_json: r#"{"webhook_url":"x"}"#.into(),
            })
            .await
            .unwrap();
        addresses.push(address.id);
    }
    let failed = job(&library, JobKind::Scan, JobState::Failed).await;
    for _ in 0..2 {
        alert_failed_job(&state, &library, &failed, JobFailure::Other).await;
    }
    let sent = library
        .notify_deliveries(None, None, None, 50)
        .await
        .unwrap()
        .items;
    let to: Vec<&str> = sent.iter().map(|d| d.destination_id.as_str()).collect();
    assert_eq!(to, [addresses[1].as_str()]);
}
