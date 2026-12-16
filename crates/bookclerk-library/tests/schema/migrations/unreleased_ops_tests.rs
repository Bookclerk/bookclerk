use super::{MigrationOp, UNRELEASED_OPS};
use bookclerk_resolve::kinds::sql_check_list;
use bookclerk_resolve::{
    Abridgement, CreditRole, Entitlement, ExpressionKind, HoldingAccess, IdentifierScheme, Level,
    MediaKind, Strength, WorkKind,
};

/// The `CREATE TABLE` statement for `table`.
fn table_ddl(table: &str) -> &'static str {
    let head = format!("CREATE TABLE IF NOT EXISTS {table} (");
    UNRELEASED_OPS
        .iter()
        .find_map(|op| match op {
            MigrationOp::Schema(sql) if sql.starts_with(&head) => Some(*sql),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no DDL for {table}"))
}

/// Asserts `table.column` checks exactly `values`.
fn assert_check(table: &str, column: &str, values: impl IntoIterator<Item = &'static str>) {
    let expected = format!("{column} IN ({})", sql_check_list(values));
    assert!(
        table_ddl(table).contains(&expected),
        "{table}.{column} does not check `{expected}`"
    );
}

#[test]
fn library_model_checks_match_the_resolver_kinds() {
    assert_check("works", "kind", WorkKind::ALL.iter().map(|k| k.as_str()));
    assert_check(
        "expressions",
        "kind",
        ExpressionKind::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "expressions",
        "abridgement",
        Abridgement::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "editions",
        "media_kind",
        MediaKind::ALL.iter().map(|k| k.as_str()),
    );
    for table in ["work_identifiers", "edition_identifiers"] {
        assert_check(
            table,
            "scheme",
            IdentifierScheme::ALL.iter().map(|k| k.as_str()),
        );
    }
    assert_check(
        "edition_identifiers",
        "strength",
        Strength::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "credits",
        "target_kind",
        Level::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "credits",
        "role",
        CreditRole::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "holdings",
        "entitlement",
        Entitlement::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "holdings",
        "access",
        HoldingAccess::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "edition_files",
        "role",
        crate::FileRole::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "edition_copies",
        "state",
        crate::CopyState::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "destination_feeds",
        "feed_state",
        crate::FeedState::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "edition_acquisitions",
        "status",
        crate::AcquireStatus::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "library_work_rows",
        "kind",
        WorkKind::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "library_work_rows",
        "acquire_status",
        crate::AcquireStatus::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "account_pace",
        "pace_mode",
        crate::pacing::PaceOverride::MODES.iter().copied(),
    );
    assert_check(
        "playback_sessions",
        "client_kind",
        crate::PlayerKind::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "metadata_claims",
        "source_kind",
        crate::ChapterSourceKind::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "edition_chapters",
        "source_kind",
        crate::ChapterSourceKind::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "metadata_claims",
        "quality",
        crate::ClaimQuality::ALL.iter().map(|k| k.as_str()),
    );
}

#[test]
fn enrich_attempt_outcomes_match_the_check() {
    assert_check(
        "edition_enrich_attempts",
        "outcome",
        crate::EnrichAttemptOutcome::ALL.iter().map(|o| o.as_str()),
    );
}

#[test]
fn notification_checks_match_the_rule_types() {
    use crate::notifications::{
        DeliveryState, DestinationKind, ALERT_ACTIONS, AUDIENCES, SEVERITIES,
    };
    assert_check(
        "notify_destinations",
        "kind",
        DestinationKind::ALL.iter().map(|k| k.as_str()),
    );
    assert_check(
        "notify_deliveries",
        "state",
        DeliveryState::ALL.iter().map(|s| s.as_str()),
    );
    assert_check(
        "notifications",
        "audience",
        AUDIENCES.iter().map(|a| a.wire_name()),
    );
    for (table, column) in [
        ("notifications", "severity"),
        ("notify_routes", "min_severity"),
        ("notify_inbox_routes", "min_severity"),
    ] {
        assert_check(table, column, SEVERITIES.iter().map(|s| s.wire_name()));
    }
    assert_check(
        "notifications",
        "alert_action",
        ALERT_ACTIONS.iter().map(|a| a.wire_name()),
    );
}
