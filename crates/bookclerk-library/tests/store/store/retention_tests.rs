use chrono::{DateTime, Duration, Utc};
use sea_orm::{ConnectionTrait, EntityTrait, PaginatorTrait};

use super::RecordPruneStep;
use crate::entities::{
    bookclerk_receipts, claim_tickets, configuration_audit, configuration_changes,
    node_enrollment_links, node_upload_sessions, oidc_auth_codes, oidc_refresh_tokens,
    portal_sessions, security_audit_events, storage_scan_generations, user_invites,
};
use crate::test_support::{sqlite::memory, Profile};

/// The fixed instant every window is measured back from.
fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

/// RFC 3339 text for `days` from [`now`] (negative is the past).
fn at(days: i64) -> String {
    (now() + Duration::days(days)).to_rfc3339()
}

/// Unix milliseconds for `days` from [`now`].
fn at_ms(days: i64) -> i64 {
    (now() + Duration::days(days)).timestamp_millis()
}

/// Inserts one row that each step must delete and one it must keep.
async fn seed(db: &impl ConnectionTrait) {
    let t = at(-1000);
    let statements = [
            format!(
                "INSERT INTO users (id, role, created_at, updated_at) VALUES \
                 (1, 'member', '{t}', '{t}'), (2, 'member', '{t}', '{t}')"
            ),
            format!(
                "INSERT INTO portal_identities (id, provider, external_user_id, user_id, created_at) \
                 VALUES (1, 'local', 'u1', 1, '{t}')"
            ),
            format!(
                "INSERT INTO nodes (node_id, library_id, created_at, incarnation, heartbeat_at, \
                 software_version, schema_state, compatible) \
                 VALUES ('n1', 'c1', '{t}', 'i', '{t}', 'v', 's', 1)"
            ),
            // Notifications: past the window goes, recent stays.
            format!(
                "INSERT INTO notifications (id, notification_type, audience, severity, title, \
                 body_text, created_at) VALUES \
                 ('n-old', 'test', 'operational', 'info', 't', 'b', '{}'), \
                 ('n-recent', 'test', 'operational', 'info', 't', 'b', '{}')",
                at(-31),
                at(-1)
            ),
            // Codes: expired goes, live stays.
            format!(
                "INSERT INTO oidc_auth_codes (code_hash, client_id, user_id, redirect_uri, \
                 code_challenge, code_challenge_method, scope, expires_at, created_at) VALUES \
                 ('c-old', 'cl', 1, 'r', 'x', 'S256', 's', '{}', '{t}'), \
                 ('c-live', 'cl', 1, 'r', 'x', 'S256', 's', '{}', '{t}')",
                at(0),
                at(1)
            ),
            // Refresh tokens: expired and revoked go, live stays.
            format!(
                "INSERT INTO oidc_refresh_tokens (grant_hash, token_hash, client_id, user_id, scope, \
                 expires_at, revoked_at, created_at) VALUES \
                 ('g-old', 'r-old', 'cl', 1, 's', '{}', NULL, '{t}'), \
                 ('g-revoked', 'r-revoked', 'cl', 1, 's', '{}', '{t}', '{t}'), \
                 ('g-live', 'r-live', 'cl', 1, 's', '{}', NULL, '{t}')",
                at(-1),
                at(30),
                at(30)
            ),
            format!(
                "INSERT INTO portal_sessions (token_hash, identity_id, expires_at, created_at) VALUES \
                 ('p-old', 1, '{}', '{t}'), ('p-live', 1, '{}', '{t}')",
                at(-1),
                at(1)
            ),
            // Tokens keep TOKEN_HISTORY_DAYS of history past expiry.
            format!(
                "INSERT INTO claim_tickets (token_hash, expires_at, created_by, created_at) VALUES \
                 ('t-old', '{}', 'op', '{t}'), ('t-recent', '{}', 'op', '{t}')",
                at(-31),
                at(-29)
            ),
            format!(
                "INSERT INTO user_invites (token_hash, role, expires_at, redeemed_at, created_by, \
                 created_at) VALUES \
                 ('i-old', 'member', '{}', '{t}', 'op', '{t}'), \
                 ('i-recent', 'member', '{}', NULL, 'op', '{t}')",
                at(-31),
                at(-29)
            ),
            format!(
                "INSERT INTO node_enrollment_links (link_id, invite_key, for_user_id, created_by, \
                 created_at, expires_at) VALUES \
                 ('l-old', 'lh-old', 1, 'op', '{t}', '{}'), \
                 ('l-recent', 'lh-recent', 1, 'op', '{t}', '{}')",
                at(-31),
                at(-29)
            ),
            // Uploads: finished and expired a day ago go; an open one and a
            // recently expired one stay. One still discarding stays while
            // its receiving node is in the library, and goes once it is not.
            format!(
                "INSERT INTO node_upload_sessions (upload_id, token_hash, node_id, job_id, \
                 lease_generation, receiving_node_id, holding_id, primary_key, manifest_json, \
                 state, created_at, expires_at) VALUES \
                 ('u-committed', 'uh1', 'n1', 'j', 1, 'n0', 'b', 'k', '{{}}', 'committed', '{t}', '{old}'), \
                 ('u-aborted', 'uh2', 'n1', 'j', 1, 'n0', 'b', 'k', '{{}}', 'aborted', '{t}', '{old}'), \
                 ('u-open', 'uh3', 'n1', 'j', 1, 'n0', 'b', 'k', '{{}}', 'open', '{t}', '{old}'), \
                 ('u-recent', 'uh4', 'n1', 'j', 1, 'n0', 'b', 'k', '{{}}', 'committed', '{t}', '{recent}'), \
                 ('u-catalog', 'uh5', 'n1', 'catalog', 1, 'n0', 'h', 'k', '{{}}', 'committed', '{t}', '{old}'), \
                 ('u-catalog-gone', 'uh6', 'n1', 'catalog', 1, 'n0', 'h', 'k', '{{}}', 'committed', '{t}', '{old}'), \
                 ('u-discarding-here', 'uh7', 'n1', 'j', 1, 'n1', 'b', 'k', '{{}}', 'discarding', '{t}', '{old}'), \
                 ('u-discarding-gone', 'uh8', 'n1', 'j', 1, 'n9', 'b', 'k', '{{}}', 'discarding', '{t}', '{old}')",
                old = at(-2),
                recent = (now() - Duration::hours(12)).to_rfc3339()
            ),
            format!(
                "INSERT INTO edition_files (destination, storage_key, owner_kind, owner_id, role, \
                 lossless, writer, written_at) VALUES \
                 ('local', 'A/b.m4b', 'edition', 'e1', 'audio', 0, 'u-catalog', '{t}')"
            ),
            // Copy grants: expired goes, live stays.
            format!(
                "INSERT INTO copy_grants (copy_id, token_hash, holder_kind, holder_id, user_id, \
                 edition_id, serving_node_id, destination, files_digest, created_at, expires_at) \
                 VALUES ('g-old', 'gh1', 'node', 'n1', 1, 'e1', 'n0', 'local', 'd', '{t}', '{}'), \
                 ('g-live', 'gh2', 'card', 'c1', 1, 'e1', 'n0', 'local', 'd', '{t}', '{}')",
                at(0),
                at(1)
            ),
            // Scans: a jobless generation silent past the window goes, a
            // fresh one stays.
            format!(
                "INSERT INTO storage_scan_generations (scan_id, instance_id, updated_at) VALUES \
                 ('s-stale', 'local', '{}'), ('s-fresh', 'local', '{}')",
                at(-2),
                (now() - Duration::hours(1)).to_rfc3339()
            ),
            "INSERT INTO storage_scan_rows (scan_id, kind, identity, object_key) VALUES \
             ('s-stale', 'object', '', 'a.m4b'), ('s-fresh', 'object', '', 'b.m4b')"
                .to_string(),
            format!(
                "INSERT INTO security_audit_events (at, actor, action) VALUES \
                 ('{}', 'op', 'old'), ('{}', 'op', 'recent')",
                at(-366),
                at(-364)
            ),
            format!(
                "INSERT INTO configuration_audit (scope_type, scope_id, namespace, schema_version, \
                 revision, actor, recorded_at) VALUES \
                 ('library', '', 'host.events', 1, 1, 'op', '{}'), \
                 ('library', '', 'host.events', 1, 2, 'op', '{}')",
                at(-366),
                at(-364)
            ),
            format!(
                "INSERT INTO configuration_changes (scope_type, scope_id, namespace, revision, \
                 committed_at) VALUES \
                 ('library', '', 'host.events', 1, '{}'), \
                 ('library', '', 'host.events', 2, '{}')",
                at(-31),
                at(-29)
            ),
            // Account mail: an old finished record goes; a recent one and an
            // old pending one stay. Expired verification and reset links go.
            format!(
                "INSERT INTO account_mail (id, kind, user_id, address, plugin_instance_id, \
                 state, created_at, updated_at) VALUES \
                 ('m-old', 'test', 1, 'a@example.com', 'email', 'delivered', '{0}', '{0}'), \
                 ('m-pending', 'test', 1, 'a@example.com', 'email', 'pending', '{0}', '{0}'), \
                 ('m-recent', 'test', 1, 'a@example.com', 'email', 'failed', '{1}', '{1}')",
                at(-31),
                at(-1)
            ),
            format!(
                "INSERT INTO email_verifications (token_hash, user_id, email, expires_at, \
                 created_at) VALUES ('v-old', 1, 'a@example.com', '{}', '{t}')",
                at(0)
            ),
            format!(
                "INSERT INTO password_resets (token_hash, user_id, email, expires_at, \
                 created_at) VALUES ('pr-old', 1, 'a@example.com', '{0}', '{0}'), \
                 ('pr-live', 2, 'b@example.com', '{1}', '{0}')",
                at(0),
                (now() + Duration::minutes(10)).to_rfc3339()
            ),
            // Prices: one last seen past the window goes, a later one stays.
            format!("INSERT INTO works (id, kind, title, created_at, updated_at) VALUES \
                 ('pw', 'book', 'T', '{t}', '{t}')"),
            format!("INSERT INTO expressions (id, work_id, kind, abridgement, created_at, \
                 updated_at) VALUES ('px', 'pw', 'narration', 'unknown', '{t}', '{t}')"),
            format!("INSERT INTO editions (id, expression_id, media_kind, title, created_at, \
                 updated_at) VALUES ('pe', 'px', 'audio', 'T', '{t}', '{t}')"),
            format!("INSERT INTO store_listings (id, plugin_key, marketplace, product_id, \
                 edition_id, title, observed_at, created_at, updated_at) VALUES \
                 ('pl', 'libro', 'us', '1', 'pe', 'T', '{t}', '{t}', '{t}')"),
            format!(
                "INSERT INTO listing_price_history (listing_id, audience, first_seen_at, \
                 last_seen_at, price_cents) VALUES \
                 ('pl', 'non_member', '{t}', '{}', 999), ('pl', 'non_member', '{}', '{}', 499)",
                at(-731),
                at(-729),
                at(-729)
            ),
            // What a patron was told goes a year after the sale ended. One
            // that may still run stays while its product has a history.
            format!(
                "INSERT INTO price_alerts (user_id, plugin_key, marketplace, product_id, \
                 currency, price_cents, alerted_at, ended_at) VALUES \
                 (1, 'libro', 'us', '1', 'USD', 499, '{old}', NULL), \
                 (1, 'libro', 'uk', '1', 'USD', 499, '{old}', NULL), \
                 (1, 'libro', 'us', 'ended', 'USD', 499, '{old}', '{old}'), \
                 (1, 'libro', 'us', 'just-ended', 'USD', 499, '{old}', '{recent}'), \
                 (1, 'libro', 'us', 'told', 'USD', 499, '{recent}', NULL)",
                old = at(-365),
                recent = at(-364)
            ),
            // A quiet sign-in count goes, unless its lockout still runs.
            format!(
                "INSERT INTO sign_in_counts (account, step, client, run, revision, failures, lockouts, \
                 last_attempt_ms, locked_until_ms) VALUES \
                 ('user:1', 'password', '', 'r', 'v', 5, 0, {0}, {0}), \
                 ('user:2', 'password', '', 'r', 'v', 5, 0, {0}, {1}), \
                 ('name:1', 'password', '', 'r', 'v', 1, 0, {2}, NULL)",
                at_ms(-1),
                at_ms(1),
                at_ms(0),
            ),
            format!(
                "INSERT INTO sign_in_clients (account, client, last_used_ms) VALUES \
                 ('user:1', 'old', {}), ('user:1', 'recent', {})",
                at_ms(-30),
                at_ms(-29)
            ),
        ];
    for sql in statements {
        db.execute_unprepared(&sql)
            .await
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

#[tokio::test]
async fn each_step_deletes_only_rows_past_its_window_under_every_profile() {
    for profile in Profile::ALL {
        let kit = memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        seed(kit.connection()).await;
        let mut removed = Vec::new();
        for step in RecordPruneStep::ALL {
            removed.push(store.prune_record_step(step, now()).await.unwrap());
        }
        assert_eq!(
            removed,
            [1, 2, 1, 1, 1, 1, 4, 1, 1, 1, 1, 1, 1, 1, 1, 0, 2, 1, 1],
            "{name}"
        );
        let grants: Vec<String> = crate::test_support::uncapped(
            crate::entities::copy_grants::Entity::find().all(kit.connection()),
        )
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.copy_id)
        .collect();
        assert_eq!(grants, ["g-live"], "{name}");
        let mut alerts: Vec<String> = crate::test_support::uncapped(
            crate::entities::price_alerts::Entity::find().all(kit.connection()),
        )
        .await
        .unwrap()
        .into_iter()
        .map(|row| format!("{}/{}", row.marketplace, row.product_id))
        .collect();
        alerts.sort();
        assert_eq!(alerts, ["us/1", "us/just-ended", "us/told"], "{name}");
        assert_eq!(kit.refused_begins(), 0, "{name}");

        let db = kit.connection();
        let codes: Vec<String> =
            crate::test_support::uncapped(oidc_auth_codes::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.code_hash)
                .collect();
        assert_eq!(codes, ["c-live"], "{name}");
        let tokens: Vec<String> =
            crate::test_support::uncapped(oidc_refresh_tokens::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.token_hash)
                .collect();
        assert_eq!(tokens, ["r-live"], "{name}");
        let sessions: Vec<String> =
            crate::test_support::uncapped(portal_sessions::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.token_hash)
                .collect();
        assert_eq!(sessions, ["p-live"], "{name}");
        let tickets: Vec<String> =
            crate::test_support::uncapped(claim_tickets::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.token_hash)
                .collect();
        assert_eq!(tickets, ["t-recent"], "{name}");
        let kept: Vec<String> =
            crate::test_support::uncapped(crate::entities::notifications::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.id)
                .collect();
        assert_eq!(kept, ["n-recent"], "{name}");
        let invites: Vec<String> =
            crate::test_support::uncapped(user_invites::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.token_hash)
                .collect();
        assert_eq!(invites, ["i-recent"], "{name}");
        let links: Vec<String> =
            crate::test_support::uncapped(node_enrollment_links::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.link_id)
                .collect();
        assert_eq!(links, ["l-recent"], "{name}");
        let resets: Vec<String> =
            crate::test_support::uncapped(crate::entities::password_resets::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.token_hash)
                .collect();
        assert_eq!(resets, ["pr-live"], "{name}");
        let mut uploads: Vec<String> =
            crate::test_support::uncapped(node_upload_sessions::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.upload_id)
                .collect();
        uploads.sort();
        // A catalog offer a file record still names stays.
        assert_eq!(
            uploads,
            ["u-catalog", "u-discarding-here", "u-open", "u-recent"],
            "{name}"
        );
        let scans: Vec<String> =
            crate::test_support::uncapped(storage_scan_generations::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.scan_id)
                .collect();
        assert_eq!(scans, ["s-fresh"], "{name}");
        assert_eq!(store.storage_scan_generation_count().await.unwrap(), 1);
        let audit: Vec<String> =
            crate::test_support::uncapped(security_audit_events::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.action)
                .collect();
        assert_eq!(audit, ["recent"], "{name}");
        let revisions: Vec<i64> =
            crate::test_support::uncapped(configuration_audit::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.revision)
                .collect();
        assert_eq!(revisions, [2], "{name}");
        let changes: Vec<i64> =
            crate::test_support::uncapped(configuration_changes::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.revision)
                .collect();
        assert_eq!(changes, [2], "{name}");

        // A second pass finds nothing left to remove.
        for step in RecordPruneStep::ALL {
            assert_eq!(
                store.prune_record_step(step, now()).await.unwrap(),
                0,
                "{name}"
            );
        }
        assert_eq!(
            configuration_changes::Entity::find()
                .count(db)
                .await
                .unwrap(),
            1
        );
    }
}

#[tokio::test]
async fn receipt_expiry_keeps_unresolved_and_live_receipts_under_every_profile() {
    for profile in Profile::ALL {
        let kit = memory(profile).await;
        let store = kit.store();
        let name = profile.name();
        let db = kit.connection();
        let t = at(-10);
        let rows = [
            ("ok-old-1", "ok", at(-3)),
            ("ok-old-2", "ok", at(-2)),
            ("failed-old", "failed", at(-1)),
            ("claimed-old", "claimed", at(-3)),
            ("applied-old", "applied", at(-3)),
            ("ok-live", "ok", at(1)),
        ];
        for (id, status, expires) in rows {
            db.execute_unprepared(&format!(
                "INSERT INTO bookclerk_receipts (operation_id, operation_kind, \
                     request_hash, status, payload, created_at, expires_at) VALUES \
                     ('{id}', 'guest_execute', 'h', '{status}', NULL, '{t}', '{expires}')"
            ))
            .await
            .unwrap();
        }
        // Bounded: oldest expiry first, at most `limit` rows a step.
        assert_eq!(
            store.prune_expired_receipts(now(), 2).await.unwrap(),
            2,
            "{name}"
        );
        assert_eq!(
            store.prune_expired_receipts(now(), 2).await.unwrap(),
            1,
            "{name}"
        );
        assert_eq!(
            store.prune_expired_receipts(now(), 2).await.unwrap(),
            0,
            "{name}"
        );
        let mut left: Vec<String> =
            crate::test_support::uncapped(bookclerk_receipts::Entity::find().all(db))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.operation_id)
                .collect();
        left.sort();
        assert_eq!(left, ["applied-old", "claimed-old", "ok-live"], "{name}");
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}
