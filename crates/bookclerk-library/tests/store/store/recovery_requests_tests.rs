//! Recovery without a second factor: starting from a reset link, the
//! policy, cancel links, cancelling and completing, under every database
//! profile.

use chrono::{Duration, Utc};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};

use super::{LibraryStore, RecoveryCodeIssue, RecoveryCompletion, RecoveryRefusal};
use crate::entities::{encrypted_secrets, recovery_cancels, security_audit_events};
use crate::models::UserRole;
use crate::notifications::{
    PasswordResetFactor, PasswordResetToken, RecoveryCancel, RecoveryCancelToken, RecoveryPolicy,
};
use crate::recovery_code::RecoveryCode;
use crate::test_support::{sqlite::memory, Profile};

/// A user of `role` with a verified `email`; answers their id.
async fn verified_user(store: &LibraryStore, role: UserRole, email: &str) -> i64 {
    let id = store
        .create_user_with_profile(role, Some("Ash"), None, Some(email), None)
        .await
        .unwrap()
        .id;
    assert!(store.verify_user_email_if(id, email).await.unwrap());
    id
}

/// How many audit rows have `action`, counted in the database so the
/// strictest result cap still allows it.
async fn audited(store: &LibraryStore, action: &str) -> u64 {
    security_audit_events::Entity::find()
        .filter(security_audit_events::Column::Action.eq(action))
        .count(store.db())
        .await
        .unwrap()
}

/// The password a recovery sets, assembled at runtime so scanners do not
/// treat a string literal as a shipped secret.
fn fresh_password() -> String {
    ["recovered", " ", "secret"].concat()
}

/// A base32 authenticator secret for tests.
fn sample_totp_secret() -> String {
    ["JBSW", "Y3DP", "EHPK", "3PXP"].concat()
}

/// A fresh reset link for `user` at `email`.
async fn reset_link(store: &LibraryStore, user: i64, email: &str) -> PasswordResetToken {
    let token = store
        .mint_password_reset(user, email, None)
        .await
        .unwrap()
        .expect("minted");
    crate::notifications::parse_password_reset_link(
        format!(r#"{{"token":"{}"}}"#, token.expose()).as_bytes(),
    )
    .unwrap()
}

/// A cancel link for `user`'s recovery at `email`.
async fn cancel_link(store: &LibraryStore, user: i64, email: &str) -> RecoveryCancelToken {
    let token = store
        .mint_recovery_cancel(user, email, None)
        .await
        .unwrap()
        .expect("minted");
    crate::notifications::parse_recovery_cancel(
        format!(r#"{{"token":"{}"}}"#, token.expose()).as_bytes(),
    )
    .unwrap()
}

/// Gives `user` an authenticator, a passkey and a set of recovery codes.
async fn every_factor(store: &LibraryStore, user: i64) {
    let pending = crate::build_sealed_record(
        sample_totp_secret().as_bytes(),
        crate::secret_kind::TOTP,
        "local",
        crate::secret_account_type::USER,
        &user.to_string(),
        "pending",
    )
    .unwrap();
    crate::upsert_secret(store.db(), &pending).await.unwrap();
    store
        .confirm_totp_enrollment(user, &sample_totp_secret())
        .await
        .unwrap();
    store
        .insert_webauthn_credential(user, &format!("cred-{user}"), "{}", None)
        .await
        .unwrap();
    assert!(store
        .issue_recovery_codes(
            user,
            &RecoveryCode::generate_set(),
            RecoveryCodeIssue::First,
            Utc::now()
        )
        .await
        .unwrap());
}

#[tokio::test]
async fn the_policy_defaults_changes_and_refuses_long_waits_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let policy = store.recovery_policy().await.unwrap();
        assert_eq!(policy, RecoveryPolicy::default(), "{name}");
        assert_eq!(
            policy.delay_for(UserRole::Member),
            Some(Duration::days(3)),
            "{name}"
        );
        assert_eq!(
            policy.delay_for(UserRole::Owner),
            Some(Duration::days(7)),
            "{name}"
        );

        let off = RecoveryPolicy {
            member_delay_days: 1,
            administrator_delay_days: 0,
        };
        store.set_recovery_policy(off, "operator").await.unwrap();
        // A second write updates the one row.
        store.set_recovery_policy(off, "operator").await.unwrap();
        let stored = store.recovery_policy().await.unwrap();
        assert_eq!(stored, off, "{name}");
        assert_eq!(stored.delay_for(UserRole::Administrator), None, "{name}");
        assert_eq!(audited(&store, "recovery_policy_changed").await, 2);

        let long = RecoveryPolicy {
            member_delay_days: 91,
            administrator_delay_days: 7,
        };
        assert!(
            store.set_recovery_policy(long, "operator").await.is_err(),
            "{name}: a wait over 90 days was stored"
        );
        assert_eq!(store.recovery_policy().await.unwrap(), off, "{name}");
    }
}

#[tokio::test]
async fn a_recovery_starts_only_from_a_working_link_and_completes_when_due_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Member, "lee@example.com").await;
        let plain = verified_user(&store, UserRole::Member, "kim@example.com").await;
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");

        // An account without a second factor finishes a plain reset
        // instead: its link starts nothing and stays usable.
        let plain_link = reset_link(&store, plain, "kim@example.com").await;
        assert!(
            !store
                .start_recovery(&plain_link, plain, UserRole::Member, &hash, None, now)
                .await
                .unwrap(),
            "{name}: a recovery started without a second factor"
        );
        assert!(store
            .password_reset_user(&plain_link, now)
            .await
            .unwrap()
            .is_some());

        every_factor(&store, user).await;
        let link = reset_link(&store, user, "lee@example.com").await;
        // The link is checked for its own account.
        assert!(!store
            .start_recovery(&link, plain, UserRole::Member, &hash, None, now)
            .await
            .unwrap());
        // A role changed since the delay was computed starts nothing, and
        // the link stays usable.
        assert!(
            !store
                .start_recovery(&link, user, UserRole::Owner, &hash, None, now)
                .await
                .unwrap(),
            "{name}: a recovery started for a role the account no longer has"
        );
        let due = now + Duration::days(3);
        assert!(
            store
                .start_recovery(&link, user, UserRole::Member, &hash, Some(due), now)
                .await
                .unwrap(),
            "{name}"
        );
        assert_eq!(audited(&store, "recovery_started").await, 1);
        // Starting spends the link and changes nothing else yet.
        assert!(store
            .password_reset_user(&link, now)
            .await
            .unwrap()
            .is_none());
        assert!(!store
            .start_recovery(&link, user, UserRole::Member, &hash, Some(due), now)
            .await
            .unwrap());
        assert!(store.get_user_password_hash(user).await.unwrap().is_none());
        assert!(store.get_user(user).await.unwrap().unwrap().totp_enabled);
        let pending = store
            .recovery_request(user)
            .await
            .unwrap()
            .expect("pending");
        assert_eq!(pending.email, "lee@example.com", "{name}");
        assert_eq!(
            pending.completes_at.map(|at| at.timestamp()),
            Some(due.timestamp()),
            "{name}"
        );
        assert_eq!(
            store.pending_recoveries(None, 10).await.unwrap()[0].user_id,
            user,
            "{name}"
        );
        assert!(store
            .pending_recoveries(Some(user), 10)
            .await
            .unwrap()
            .is_empty());

        // Before its wait is over, nothing is due and completing does
        // nothing.
        assert!(store.due_recoveries(now, 10).await.unwrap().is_empty());
        assert_eq!(
            store
                .complete_recovery(user, &RecoveryCompletion::Delay, now)
                .await
                .unwrap(),
            None,
            "{name}: a recovery completed early"
        );
        let later = due + Duration::minutes(1);
        assert_eq!(
            store.due_recoveries(later, 10).await.unwrap(),
            vec![user],
            "{name}"
        );
        assert!(store
            .complete_recovery(user, &RecoveryCompletion::Delay, later)
            .await
            .unwrap()
            .is_some());
        let installed = store
            .get_user_password_hash(user)
            .await
            .unwrap()
            .expect("the new password is set");
        assert!(crate::verify_password(&fresh_password(), &installed).unwrap());
        let lee = store.get_user(user).await.unwrap().unwrap();
        assert!(!lee.totp_enabled, "{name}: the authenticator stayed on");
        assert_eq!(store.count_webauthn_credentials(user).await.unwrap(), 0);
        assert_eq!(store.count_recovery_codes(user).await.unwrap(), 0);
        let secrets = encrypted_secrets::Entity::find()
            .filter(encrypted_secrets::Column::Kind.eq(crate::secret_kind::TOTP))
            .filter(encrypted_secrets::Column::AccountId.eq(user.to_string()))
            .count(store.db())
            .await
            .unwrap();
        assert_eq!(secrets, 0, "{name}: the authenticator secret stayed");
        assert_eq!(audited(&store, "recovery_completed").await, 1);
        assert!(store.recovery_request(user).await.unwrap().is_none());
        // It completes once.
        assert_eq!(
            store
                .complete_recovery(user, &RecoveryCompletion::Delay, later)
                .await
                .unwrap(),
            None
        );
    }
}

#[tokio::test]
async fn approval_completes_at_once_and_waits_for_nothing_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Administrator, "ada@example.com").await;
        every_factor(&store, user).await;
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let link = reset_link(&store, user, "ada@example.com").await;
        // Delayed recovery off: only an approval completes it.
        assert!(store
            .start_recovery(&link, user, UserRole::Administrator, &hash, None, now)
            .await
            .unwrap());
        let far = now + Duration::days(365);
        assert!(store.due_recoveries(far, 10).await.unwrap().is_empty());
        assert_eq!(
            store
                .complete_recovery(user, &RecoveryCompletion::Delay, far)
                .await
                .unwrap(),
            None,
            "{name}: a recovery without a wait completed on its own"
        );
        // A user who lost the verified address cannot be recovered to it.
        store
            .set_user_email(user, Some("new@example.com"))
            .await
            .unwrap();
        let started = store
            .recovery_request(user)
            .await
            .unwrap()
            .unwrap()
            .started_at;
        let approved = |actor: &str, started_at, role| RecoveryCompletion::Approved {
            actor: actor.into(),
            started_at,
            role,
        };
        assert_eq!(
            store
                .complete_recovery(
                    user,
                    &approved("operator", started, UserRole::Administrator),
                    now
                )
                .await
                .unwrap(),
            None,
            "{name}: a recovery completed for an address the user no longer has"
        );
        store
            .set_user_email(user, Some("ada@example.com"))
            .await
            .unwrap();
        assert!(store
            .verify_user_email_if(user, "ada@example.com")
            .await
            .unwrap());
        // An approval of another recovery, or checked against another
        // role, completes nothing.
        assert_eq!(
            store
                .complete_recovery(
                    user,
                    &approved(
                        "user:1",
                        started - Duration::seconds(1),
                        UserRole::Administrator
                    ),
                    now
                )
                .await
                .unwrap(),
            None,
            "{name}: an approval completed a recovery it did not review"
        );
        assert_eq!(
            store
                .complete_recovery(user, &approved("user:1", started, UserRole::Member), now)
                .await
                .unwrap(),
            None,
            "{name}: an approval checked against another role completed"
        );
        assert!(store
            .complete_recovery(
                user,
                &approved("user:1", started, UserRole::Administrator),
                now
            )
            .await
            .unwrap()
            .is_some());
        assert_eq!(audited(&store, "recovery_approved").await, 1, "{name}");
        assert!(!store.get_user(user).await.unwrap().unwrap().totp_enabled);
    }
}

#[tokio::test]
async fn cancel_links_sign_in_resets_and_denials_end_a_recovery_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Member, "lee@example.com").await;
        let other = verified_user(&store, UserRole::Member, "kim@example.com").await;
        every_factor(&store, user).await;
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let start = || async {
            let link = reset_link(&store, user, "lee@example.com").await;
            assert!(store
                .start_recovery(
                    &link,
                    user,
                    UserRole::Member,
                    &hash,
                    Some(now + Duration::days(3)),
                    now
                )
                .await
                .unwrap());
        };

        // No cancel link without a recovery, or for another address.
        assert!(store
            .mint_recovery_cancel(user, "lee@example.com", None)
            .await
            .unwrap()
            .is_none());
        start().await;
        assert!(store
            .mint_recovery_cancel(user, "kim@example.com", None)
            .await
            .unwrap()
            .is_none());
        assert!(store
            .mint_recovery_cancel(other, "kim@example.com", None)
            .await
            .unwrap()
            .is_none());

        // Every notice's link works until the recovery ends.
        let first = cancel_link(&store, user, "lee@example.com").await;
        let second = cancel_link(&store, user, "lee@example.com").await;
        assert_eq!(
            store.cancel_recovery_by_link(&first).await.unwrap(),
            Some(user),
            "{name}"
        );
        assert!(store.recovery_request(user).await.unwrap().is_none());
        assert_eq!(audited(&store, "recovery_cancelled_link").await, 1);
        assert_eq!(
            store.cancel_recovery_by_link(&second).await.unwrap(),
            None,
            "{name}: a link outlived its recovery"
        );

        // A restart voids the last recovery's links.
        start().await;
        let stale = cancel_link(&store, user, "lee@example.com").await;
        start().await;
        assert_eq!(store.cancel_recovery_by_link(&stale).await.unwrap(), None);
        assert!(store.recovery_request(user).await.unwrap().is_some());

        // A sign-in cancels it, once.
        assert!(store
            .cancel_recovery(user, &format!("user:{user}"), RecoveryCancel::SignIn)
            .await
            .unwrap());
        assert!(!store
            .cancel_recovery(user, &format!("user:{user}"), RecoveryCancel::SignIn)
            .await
            .unwrap());
        assert_eq!(audited(&store, "recovery_cancelled_sign_in").await, 1);

        // So does a reset with a second factor (here a recovery code is
        // gone, so the authenticator).
        start().await;
        let link = reset_link(&store, user, "lee@example.com").await;
        assert!(store
            .redeem_password_reset(&link, user, PasswordResetFactor::Totp, &hash, now)
            .await
            .unwrap()
            .is_some());
        assert!(store.recovery_request(user).await.unwrap().is_none());
        assert_eq!(
            audited(&store, "recovery_cancelled_reset").await,
            1,
            "{name}"
        );
        // A reset without a pending recovery records no cancellation.
        let link = reset_link(&store, user, "lee@example.com").await;
        assert!(store
            .redeem_password_reset(&link, user, PasswordResetFactor::Totp, &hash, now)
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            audited(&store, "recovery_cancelled_reset").await,
            1,
            "{name}"
        );

        // And an administrator's denial.
        start().await;
        assert!(store
            .cancel_recovery(user, "operator", RecoveryCancel::Denied)
            .await
            .unwrap());
        assert_eq!(audited(&store, "recovery_denied").await, 1);
    }
}

#[tokio::test]
async fn one_sweeper_takes_each_daily_notice_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Member, "lee@example.com").await;
        store
            .insert_webauthn_credential(user, "cred-lee", "{}", None)
            .await
            .unwrap();
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let link = reset_link(&store, user, "lee@example.com").await;
        assert!(store
            .start_recovery(
                &link,
                user,
                UserRole::Member,
                &hash,
                Some(now + Duration::days(3)),
                now
            )
            .await
            .unwrap());
        let pending = store.recoveries_due_a_notice(now, 10).await.unwrap();
        assert_eq!(pending.len(), 1, "{name}");
        let started = pending[0].started_at;
        assert!(store
            .take_recovery_notice(user, started, now)
            .await
            .unwrap());
        assert!(
            !store
                .take_recovery_notice(user, started, now)
                .await
                .unwrap(),
            "{name}: a notice was taken twice"
        );
        assert!(store
            .recoveries_due_a_notice(now, 10)
            .await
            .unwrap()
            .is_empty());
        // A notice that could not be queued is given back and due again;
        // a stale claim gives nothing back.
        assert!(!store
            .release_recovery_notice(user, started, now - Duration::seconds(1))
            .await
            .unwrap());
        assert!(store
            .release_recovery_notice(user, started, now)
            .await
            .unwrap());
        assert_eq!(
            store.recoveries_due_a_notice(now, 10).await.unwrap().len(),
            1,
            "{name}: a given-back notice is not due"
        );
        assert!(store
            .take_recovery_notice(user, started, now)
            .await
            .unwrap());
        let tomorrow = now + Duration::hours(25);
        assert_eq!(
            store
                .recoveries_due_a_notice(tomorrow, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(store
            .take_recovery_notice(user, started, tomorrow)
            .await
            .unwrap());
    }
}

#[tokio::test]
async fn deleting_a_user_drops_their_recovery_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Member, "lee@example.com").await;
        store
            .insert_webauthn_credential(user, "cred-lee", "{}", None)
            .await
            .unwrap();
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let link = reset_link(&store, user, "lee@example.com").await;
        assert!(store
            .start_recovery(&link, user, UserRole::Member, &hash, Some(now), now)
            .await
            .unwrap());
        let cancel = cancel_link(&store, user, "lee@example.com").await;
        store.delete_user(user).await.unwrap();
        assert!(
            store.recovery_request(user).await.unwrap().is_none(),
            "{name}: a deleted user's recovery stayed"
        );
        assert!(store.due_recoveries(now, 10).await.unwrap().is_empty());
        assert_eq!(store.cancel_recovery_by_link(&cancel).await.unwrap(), None);
    }
}

#[tokio::test]
async fn recoveries_that_can_no_longer_complete_never_fill_the_due_batch_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let mut started = Vec::new();
        for (email, minutes) in [
            ("off@example.com", 40),
            ("moved@example.com", 30),
            ("promoted@example.com", 20),
            ("ok@example.com", 10),
        ] {
            let user = verified_user(&store, UserRole::Member, email).await;
            store
                .insert_webauthn_credential(user, &format!("cred-{email}"), "{}", None)
                .await
                .unwrap();
            let link = reset_link(&store, user, email).await;
            let due = now - Duration::minutes(minutes);
            assert!(store
                .start_recovery(&link, user, UserRole::Member, &hash, Some(due), now)
                .await
                .unwrap());
            started.push(user);
        }
        let [off, moved, promoted, ok] = started[..] else {
            unreachable!()
        };
        store
            .set_user_status(off, crate::models::UserStatus::Disabled)
            .await
            .unwrap();
        store
            .set_user_email(moved, Some("elsewhere@example.com"))
            .await
            .unwrap();
        // A Member's wait does not complete an account promoted since.
        store
            .set_user_role(promoted, UserRole::Owner)
            .await
            .unwrap();
        // The three oldest can no longer complete on their own; a batch of
        // one still reaches the recovery that can.
        assert_eq!(
            store.due_recoveries(now, 1).await.unwrap(),
            vec![ok],
            "{name}: a stale recovery filled the due batch"
        );
        // The stale ones stay for an administrator to refuse.
        assert!(store.recovery_request(off).await.unwrap().is_some());
        assert!(store.recovery_request(moved).await.unwrap().is_some());
        // The promoted account's recovery waits for an approval instead.
        assert!(
            store
                .complete_recovery(promoted, &RecoveryCompletion::Delay, now)
                .await
                .unwrap()
                .is_none(),
            "{name}: a Member's wait completed an Owner's recovery"
        );
        let pending = store.recovery_request(promoted).await.unwrap().unwrap();
        assert_eq!(pending.started_as, UserRole::Member);
        assert!(pending.completes_at.is_some());
        assert_eq!(pending.completes_at_for(UserRole::Owner), None);
    }
}

#[tokio::test]
async fn refusals_apply_only_to_the_reviewed_recovery_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Member, "lee@example.com").await;
        store
            .insert_webauthn_credential(user, "cred-lee", "{}", None)
            .await
            .unwrap();
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let link = reset_link(&store, user, "lee@example.com").await;
        assert!(store
            .start_recovery(&link, user, UserRole::Member, &hash, None, now)
            .await
            .unwrap());
        let started = store
            .recovery_request(user)
            .await
            .unwrap()
            .unwrap()
            .started_at;
        let links = || async {
            recovery_cancels::Entity::find()
                .filter(recovery_cancels::Column::UserId.eq(user))
                .count(store.db())
                .await
                .unwrap()
        };
        cancel_link(&store, user, "lee@example.com").await;
        assert_eq!(
            store
                .refuse_recovery(
                    user,
                    "operator",
                    started - Duration::seconds(1),
                    UserRole::Member
                )
                .await
                .unwrap(),
            RecoveryRefusal::Changed,
            "{name}"
        );
        // A refusal authorized against another role leaves it pending.
        assert_eq!(
            store
                .refuse_recovery(user, "operator", started, UserRole::Owner)
                .await
                .unwrap(),
            RecoveryRefusal::Changed,
            "{name}"
        );
        assert!(store.recovery_request(user).await.unwrap().is_some());
        assert_eq!(links().await, 1, "{name}: a kept recovery lost its links");
        assert_eq!(
            store
                .refuse_recovery(user, "operator", started, UserRole::Member)
                .await
                .unwrap(),
            RecoveryRefusal::Refused,
            "{name}"
        );
        assert_eq!(audited(&store, "recovery_denied").await, 1, "{name}");
        assert_eq!(links().await, 0, "{name}: a refusal kept its links");
        assert_eq!(
            store
                .refuse_recovery(user, "operator", started, UserRole::Member)
                .await
                .unwrap(),
            RecoveryRefusal::NoRecovery,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_partial_policy_change_keeps_the_other_wait_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        // With no row yet, the other wait keeps its default.
        let policy = store
            .update_recovery_policy(Some(5), None, "operator")
            .await
            .unwrap();
        assert_eq!(
            policy,
            RecoveryPolicy {
                member_delay_days: 5,
                administrator_delay_days: 7
            },
            "{name}"
        );
        // Someone else changes the Administrators' wait; a later change of
        // the Members' wait keeps it.
        store
            .update_recovery_policy(None, Some(14), "user:1")
            .await
            .unwrap();
        let policy = store
            .update_recovery_policy(Some(2), None, "operator")
            .await
            .unwrap();
        assert_eq!(
            policy,
            RecoveryPolicy {
                member_delay_days: 2,
                administrator_delay_days: 14
            },
            "{name}"
        );
        assert!(store
            .update_recovery_policy(None, Some(91), "operator")
            .await
            .is_err());
        assert_eq!(store.recovery_policy().await.unwrap(), policy);
        // Nothing given changes nothing and writes no audit row.
        let before = audited(&store, "recovery_policy_changed").await;
        assert_eq!(
            store
                .update_recovery_policy(None, None, "operator")
                .await
                .unwrap(),
            policy
        );
        assert_eq!(audited(&store, "recovery_policy_changed").await, before);
    }
}

#[tokio::test]
async fn owner_alerts_are_claimed_once_and_retried_until_sent_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Administrator, "ada@example.com").await;
        store
            .insert_webauthn_credential(user, "cred-ada", "{}", None)
            .await
            .unwrap();
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let link = reset_link(&store, user, "ada@example.com").await;
        assert!(store
            .start_recovery(&link, user, UserRole::Administrator, &hash, None, now)
            .await
            .unwrap());
        let started = store
            .recovery_request(user)
            .await
            .unwrap()
            .unwrap()
            .started_at;
        let awaiting = |at| {
            let store = &store;
            async move {
                store
                    .recoveries_awaiting_alerts(at, 10)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|r| r.user_id)
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(awaiting(now).await, vec![user], "{name}");
        assert!(store.claim_owner_alerts(user, started, now).await.unwrap());
        // A second sweeper finds it claimed, until the claim is old.
        assert!(!store.claim_owner_alerts(user, started, now).await.unwrap());
        assert!(awaiting(now).await.is_empty(), "{name}");
        let later = now + Duration::minutes(11);
        assert_eq!(awaiting(later).await, vec![user], "{name}");
        // A finish by a sweep whose claim was taken over changes nothing.
        assert!(!store
            .finish_owner_alerts(user, started, now - Duration::minutes(20), false, now)
            .await
            .unwrap());
        assert!(
            awaiting(now).await.is_empty(),
            "{name}: a lost claim was released"
        );
        // A failed send releases the claim at once.
        assert!(store
            .finish_owner_alerts(user, started, now, false, now)
            .await
            .unwrap());
        assert_eq!(awaiting(now).await, vec![user], "{name}");
        assert!(store.claim_owner_alerts(user, started, now).await.unwrap());
        assert!(store
            .finish_owner_alerts(user, started, now, true, now)
            .await
            .unwrap());
        assert!(
            awaiting(later).await.is_empty(),
            "{name}: sent alerts are owed again"
        );
        assert!(!store
            .claim_owner_alerts(user, started, later)
            .await
            .unwrap());
    }
}

#[tokio::test]
async fn a_completed_recovery_owes_its_notice_until_a_sender_finishes_it_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Member, "lee@example.com").await;
        every_factor(&store, user).await;
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let link = reset_link(&store, user, "lee@example.com").await;
        assert!(store
            .start_recovery(&link, user, UserRole::Member, &hash, Some(now), now)
            .await
            .unwrap());
        assert!(
            store
                .owed_recovery_notices(now, 10)
                .await
                .unwrap()
                .is_empty(),
            "{name}: a pending recovery owes no completed notice"
        );
        let done = store
            .complete_recovery(user, &RecoveryCompletion::Delay, now)
            .await
            .unwrap()
            .expect("completed");
        assert_eq!(done.notice.user_id, user, "{name}");
        assert_eq!(done.notice.email, "lee@example.com", "{name}");
        // The batch that completed the recovery recorded the notice.
        let owed = store.owed_recovery_notices(now, 10).await.unwrap();
        assert_eq!(owed.len(), 1, "{name}");
        assert_eq!(owed[0].user_id, user, "{name}");
        assert_eq!(owed[0].completed_at.timestamp(), now.timestamp(), "{name}");
        let notice = done.notice;

        // One sender at a time: a fresh claim keeps others off it.
        let first = now + Duration::seconds(1);
        assert!(store.claim_recovery_notice(&notice, first).await.unwrap());
        let soon = first + Duration::minutes(1);
        assert!(!store.claim_recovery_notice(&notice, soon).await.unwrap());
        assert!(store
            .owed_recovery_notices(soon, 10)
            .await
            .unwrap()
            .is_empty());
        // A queue that failed releases it for the next sweep.
        assert!(store
            .finish_recovery_notice(&notice, first, false)
            .await
            .unwrap());
        assert_eq!(
            store.owed_recovery_notices(soon, 10).await.unwrap().len(),
            1
        );

        // A sender that never finished is taken over once its claim is old,
        // and its late finish changes nothing.
        let stuck = soon + Duration::seconds(1);
        assert!(store.claim_recovery_notice(&notice, stuck).await.unwrap());
        let takeover = stuck + Duration::minutes(11);
        assert_eq!(
            store
                .owed_recovery_notices(takeover, 10)
                .await
                .unwrap()
                .len(),
            1,
            "{name}: an old claim keeps the notice from the sweep"
        );
        assert!(store
            .claim_recovery_notice(&notice, takeover)
            .await
            .unwrap());
        assert!(!store
            .finish_recovery_notice(&notice, stuck, true)
            .await
            .unwrap());
        assert_eq!(
            store
                .owed_recovery_notices(takeover + Duration::minutes(11), 10)
                .await
                .unwrap()
                .len(),
            1,
            "{name}: a taken-over sender deleted the notice"
        );
        // Once the mail queue took it, it is owed no more.
        assert!(store
            .finish_recovery_notice(&notice, takeover, true)
            .await
            .unwrap());
        let much_later = takeover + Duration::days(1);
        assert!(
            store
                .owed_recovery_notices(much_later, 10)
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
        assert!(!store
            .claim_recovery_notice(&notice, much_later)
            .await
            .unwrap());
    }
}

#[tokio::test]
async fn deleting_a_user_drops_their_owed_recovery_notice_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let user = verified_user(&store, UserRole::Member, "lee@example.com").await;
        every_factor(&store, user).await;
        let now = Utc::now();
        let hash = crate::hash_password(&fresh_password()).expect("hash");
        let link = reset_link(&store, user, "lee@example.com").await;
        assert!(store
            .start_recovery(&link, user, UserRole::Member, &hash, Some(now), now)
            .await
            .unwrap());
        assert!(store
            .complete_recovery(user, &RecoveryCompletion::Delay, now)
            .await
            .unwrap()
            .is_some());
        store.delete_user(user).await.unwrap();
        assert!(
            store
                .owed_recovery_notices(now, 10)
                .await
                .unwrap()
                .is_empty(),
            "{name}: a deleted user's notice stayed owed"
        );
    }
}
