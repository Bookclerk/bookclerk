//! Compiles a resolved listing's writes into one guarded SQL batch.
//!
//! Every write carries its own guard in a `WHERE` clause so no statement
//! depends on reading an earlier one's result in the host:
//!
//! - the new work, expression and edition are inserted only while the
//!   listing is still unstored and none of its strong identifiers has an
//!   owner (another writer that got there first makes them no-ops);
//! - identifiers, the listing and the holding are written only when the
//!   edition they reference exists;
//! - a stored listing is refreshed only while it still sells the edition
//!   the plan was made from;
//! - identifiers and the listing never join an edition when another
//!   writer gave it a different value of one of the plan's strong schemes,
//!   or gave one of the plan's strong identifiers to another edition;
//! - conflicts and events are written only when the listing now sells the
//!   planned edition, which is also the batch's `ok` / `retry` outcome.
//!   Events also ignore a dedup-key clash, which a concurrent batch for the
//!   same holding can cause between its `NOT EXISTS` check and insert;
//! - outside word fills, credits and identifies only works the library does
//!   not vouch for (`works.vouched`), and never rewrites a vouched listing;
//! - the identifiers the library's word takes off a doubtful work go first,
//!   while the listing is unchanged and only if still doubtful, so the
//!   guards above see them unowned;
//! - a doubtful work is confirmed only while outside word has added nothing
//!   the plan did not account for; otherwise the batch answers `retry`, as
//!   it does, clearing nothing, when another scan confirmed the work first.

use bookclerk_plugin_abi::{DbType, DbValue};

use super::named::{j_i64, j_opt_i64, j_opt_str, j_str, sql, SqlStmt};
use crate::atomic_ops::atomic_status;
use crate::library_link::{
    CreditBatchParams, LinkWorkConfirmation, LinkWorkRow, ListingLinkParams,
};
use crate::HOLDING_ADDED;

/// Real bind, or a typed REAL null.
fn j_opt_f64(n: Option<f64>) -> DbValue {
    match n {
        Some(v) if v.is_finite() => DbValue::Float64(v),
        Some(_) | None => DbValue::Null(DbType::Float64),
    }
}

/// `n` comma-separated placeholders.
fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// The guard on a new work, expression or edition, with its binds:
/// the listing is unstored (when the plan inserts it) and no strong key
/// has an owner.
fn creation_gate(p: &ListingLinkParams) -> (String, Vec<DbValue>) {
    let mut parts = vec!["1 = 1".to_string()];
    let mut binds = Vec::new();
    if p.listing_is_new {
        parts.push(
            "NOT EXISTS (SELECT 1 FROM store_listings \
             WHERE plugin_key = ? AND marketplace = ? AND product_id = ?)"
                .to_string(),
        );
        binds.extend([
            j_str(&p.plugin_key),
            j_str(&p.marketplace),
            j_str(&p.product_id),
        ]);
    }
    if !p.gate_strong_keys.is_empty() {
        parts.push(format!(
            "NOT EXISTS (SELECT 1 FROM edition_identifiers WHERE strong_key IN ({}))",
            placeholders(p.gate_strong_keys.len())
        ));
        binds.extend(p.gate_strong_keys.iter().map(|k| j_str(k)));
    }
    // The plan only attaches work identifiers no work owned when it was
    // made; one claimed since means the new rows would split the work.
    for id in &p.work_identifiers {
        parts.push(
            "NOT EXISTS (SELECT 1 FROM work_identifiers WHERE scheme = ? AND value = ?)"
                .to_string(),
        );
        binds.extend([j_str(&id.scheme), j_str(&id.value)]);
    }
    (parts.join(" AND "), binds)
}

/// The predicate "since the snapshot, the edition gained another value of
/// one of the plan's strong schemes, another edition claimed one of the
/// plan's strong identifiers, or another work claimed one of the plan's
/// work identifiers", with its binds.
///
/// Any of these changes by another writer between the snapshot and this
/// batch means the plan's identifiers and listing must not be attached;
/// the batch answers `retry` so the resolver sees the new state.
fn strong_clash(p: &ListingLinkParams) -> (String, Vec<DbValue>) {
    let mut parts = Vec::new();
    let mut binds = Vec::new();
    for id in &p.work_identifiers {
        parts.push(
            "EXISTS (SELECT 1 FROM work_identifiers WHERE scheme = ? AND value = ? \
             AND work_id <> ?)",
        );
        binds.extend([j_str(&id.scheme), j_str(&id.value), j_str(&p.work_id)]);
    }
    for id in p
        .edition_identifiers
        .iter()
        .filter(|id| id.strong_key.is_some())
    {
        parts.push(
            "EXISTS (SELECT 1 FROM edition_identifiers WHERE edition_id = ? AND scheme = ? \
             AND marketplace = ? AND strong_key IS NOT NULL AND value <> ?)",
        );
        binds.extend([
            j_str(&p.edition_id),
            j_str(&id.scheme),
            j_str(&id.marketplace),
            j_str(&id.value),
        ]);
        // The plan only attaches strong identifiers no edition owned when
        // it was made; another edition claiming one since is a clash too.
        parts.push(
            "EXISTS (SELECT 1 FROM edition_identifiers WHERE strong_key = ? AND edition_id <> ?)",
        );
        binds.extend([j_opt_str(id.strong_key.as_deref()), j_str(&p.edition_id)]);
    }
    if parts.is_empty() {
        return ("1 = 0".to_string(), Vec::new());
    }
    (format!("({})", parts.join(" OR ")), binds)
}

/// The predicate "nobody stored or relinked the listing since the
/// snapshot", with its binds: it is still unstored when the plan inserts
/// it, or still sells the edition the plan was made from.
///
/// Identifiers are attached before the listing is written, so they carry
/// this guard themselves; otherwise a batch that loses the listing to
/// another writer would still leave its identifiers on an edition the
/// listing does not sell.
fn listing_unchanged(p: &ListingLinkParams) -> (String, Vec<DbValue>) {
    if p.listing_is_new {
        return (
            "NOT EXISTS (SELECT 1 FROM store_listings \
             WHERE plugin_key = ? AND marketplace = ? AND product_id = ?)"
                .to_string(),
            vec![
                j_str(&p.plugin_key),
                j_str(&p.marketplace),
                j_str(&p.product_id),
            ],
        );
    }
    match &p.stored_edition_id {
        Some(stored) => (
            "EXISTS (SELECT 1 FROM store_listings WHERE id = ? AND edition_id = ?)".to_string(),
            vec![j_str(&p.listing_id), j_str(stored)],
        ),
        None => ("1 = 1".to_string(), Vec::new()),
    }
}

/// The predicate "the library does not vouch for the planned edition's
/// work", with its binds: what outside word needs to write on it.
fn doubtful(p: &ListingLinkParams) -> (&'static str, Vec<DbValue>) {
    (
        "NOT EXISTS (SELECT 1 FROM works w JOIN expressions x ON x.work_id = w.id \
         JOIN editions e ON e.expression_id = x.id WHERE e.id = ? AND w.vouched = 1)",
        vec![j_str(&p.edition_id)],
    )
}

/// The predicate "this batch confirmed the work", with its binds.
///
/// Another scan may have confirmed the work since the plan was made. Its
/// credits, series and text are the library's by now, so a batch that lost
/// that race must neither clear them nor report success. The mark carries
/// the batch's own time, which tells the two apart.
fn confirmed_here(c: &LinkWorkConfirmation, now: &str) -> (&'static str, Vec<DbValue>) {
    (
        "EXISTS (SELECT 1 FROM works WHERE id = ? AND vouched = 1 AND updated_at = ?)",
        vec![j_str(&c.work_id), j_str(now)],
    )
}

/// The statements that confirm a doubtful work with the library's word.
///
/// The first marks the work vouched, only while it is still the one the
/// plan saw; the rest follow from that mark, so they do nothing when it did
/// not take. They drop every credit, series and text outside word wrote
/// (the listing's own follow in the credit and text batches) and vouch for
/// the identifiers the listing accounts for. Another edition that only the
/// library's own listings and identifiers describe keeps its credits: they
/// are the library's word already.
fn confirm_work(p: &ListingLinkParams, c: &LinkWorkConfirmation, now: &str) -> Vec<SqlStmt> {
    let (is_linked, linked_binds) = linked(p);
    let mut binds = vec![
        j_str(&c.title),
        j_str(now),
        j_str(&c.work_id),
        j_str(&c.match_key),
        j_str(c.parent_work_id.as_deref().unwrap_or_default()),
        j_str(&c.work_id),
    ];
    // The very identifiers the plan accounted for, not as many: outside word
    // may have replaced one since.
    let other_edition_identifier = " AND NOT (i.scheme = ? AND i.value = ? AND i.marketplace = ?)"
        .repeat(c.edition_identifiers.len());
    for id in &c.edition_identifiers {
        binds.extend([j_str(&id.scheme), j_str(&id.value), j_str(&id.marketplace)]);
    }
    binds.push(j_str(&c.work_id));
    let other_work_identifier =
        " AND NOT (scheme = ? AND value = ?)".repeat(c.work_identifiers.len());
    for id in &c.work_identifiers {
        binds.extend([j_str(&id.scheme), j_str(&id.value)]);
    }
    binds.extend(linked_binds);
    let mut out = vec![sql(
        &format!(
            "UPDATE works SET vouched = 1, title = ?, description = NULL, subjects = NULL, \
             categories = NULL, cover_url = NULL, text_version = NULL, updated_at = ? \
             WHERE id = ? AND vouched = 0 AND match_key = ? \
               AND COALESCE(parent_work_id, '') = ? \
               AND NOT EXISTS (SELECT 1 FROM edition_identifiers i \
                    JOIN editions e ON e.id = i.edition_id \
                    JOIN expressions x ON x.id = e.expression_id \
                    WHERE x.work_id = ? AND i.vouched = 0{other_edition_identifier}) \
               AND NOT EXISTS (SELECT 1 FROM work_identifiers \
                    WHERE work_id = ? AND vouched = 0{other_work_identifier}) \
               AND {is_linked}"
        ),
        binds,
    )];
    let work = || j_str(&c.work_id);
    let (confirmed, confirmed_binds) = confirmed_here(c, now);
    let gated = |mut binds: Vec<DbValue>| {
        binds.extend(confirmed_binds.clone());
        binds
    };
    let editions = "(SELECT e.id FROM editions e JOIN expressions x ON x.id = e.expression_id \
                    WHERE x.work_id = ?)";
    out.push(sql(
        &format!("DELETE FROM work_text_parts WHERE work_id = ? AND {confirmed}"),
        gated(vec![work()]),
    ));
    out.push(sql(
        &format!("DELETE FROM series_entries WHERE work_id = ? AND {confirmed}"),
        gated(vec![work()]),
    ));
    // The listing's own edition is among them: it gets the listing's credits.
    let retold = |column: &str| {
        format!(
            "(SELECT e.{column} FROM editions e JOIN expressions x ON x.id = e.expression_id \
              WHERE x.work_id = ? AND (e.id = ? \
                OR NOT EXISTS (SELECT 1 FROM store_listings l WHERE l.edition_id = e.id) \
                OR EXISTS (SELECT 1 FROM store_listings l \
                    WHERE l.edition_id = e.id AND l.vouched = 0) \
                OR EXISTS (SELECT 1 FROM edition_identifiers i \
                    WHERE i.edition_id = e.id AND i.vouched = 0)))"
        )
    };
    let (retold_expressions, retold_editions) = (retold("expression_id"), retold("id"));
    let own_edition = || j_str(&c.edition.id);
    out.push(sql(
        &format!(
            "DELETE FROM credits WHERE (\
                (target_kind = 'work' AND target_id = ?) \
                OR (target_kind = 'expression' AND target_id IN {retold_expressions}) \
                OR (target_kind = 'edition' AND target_id IN {retold_editions})) \
             AND {confirmed}"
        ),
        gated(vec![work(), work(), own_edition(), work(), own_edition()]),
    ));
    out.push(sql(
        &format!(
            "UPDATE edition_identifiers SET vouched = 1 \
             WHERE vouched = 0 AND edition_id IN {editions} AND {confirmed}"
        ),
        gated(vec![work()]),
    ));
    out.push(sql(
        &format!(
            "UPDATE work_identifiers SET vouched = 1 \
             WHERE vouched = 0 AND work_id = ? AND {confirmed}"
        ),
        gated(vec![work()]),
    ));
    // What an enricher found followed outside word's title, so every edition
    // is looked up again.
    out.push(sql(
        &format!(
            "UPDATE editions SET enrich_source = NULL, enrich_confidence = NULL, \
             enrich_updated_at = NULL, cover_url = NULL, updated_at = ? \
             WHERE id IN {editions} AND {confirmed}"
        ),
        gated(vec![j_str(now), work()]),
    ));
    let e = &c.edition;
    out.push(sql(
        &format!(
            "UPDATE editions SET media_kind = ?, title = ?, subtitle = ?, published_at = ?, \
             duration_minutes = ? WHERE id = ? AND {confirmed}"
        ),
        gated(vec![
            j_str(&e.media_kind),
            j_str(&e.title),
            j_opt_str(e.subtitle.as_deref()),
            j_opt_str(e.published_at.as_deref()),
            j_opt_i64(e.duration_minutes),
            j_str(&e.id),
        ]),
    ));
    if let Some(x) = &c.expression {
        out.push(sql(
            &format!(
                "UPDATE expressions SET language = ?, abridgement = ?, credit_key = ?, \
                 updated_at = ? WHERE id = ? AND kind = ? AND {confirmed}"
            ),
            gated(vec![
                j_opt_str(x.language.as_deref()),
                j_str(&x.abridgement),
                j_str(&x.credit_key),
                j_str(now),
                j_str(&x.id),
                j_str(&x.kind),
            ]),
        ));
    }
    out.push(sql(
        &format!(
            "UPDATE store_listings SET vouched = 1 WHERE id = ? AND edition_id = ? AND {confirmed}"
        ),
        gated(vec![j_str(&p.listing_id), j_str(&p.edition_id)]),
    ));
    out
}

/// The predicate "no work the matcher would have chosen appeared since the
/// snapshot", with its binds, for the new work `w`.
///
/// The plan creates a work only when the matcher found none (or several)
/// with its key; a same-key work another writer stored since would make
/// two works of one book, so the work is held back and the batch answers
/// `retry`. Works the snapshot already held stay allowed.
fn new_rivals(p: &ListingLinkParams, w: &LinkWorkRow) -> (String, Vec<DbValue>) {
    if w.match_key.is_empty() {
        return ("1 = 1".to_string(), Vec::new());
    }
    let mut sql =
        "NOT EXISTS (SELECT 1 FROM works o WHERE o.match_key = ? AND o.kind = ?".to_string();
    let mut binds = vec![j_str(&w.match_key), j_str(&w.kind)];
    // The matcher only joins an episode within its show, and a book or a
    // show only among works without a parent. (An episode whose show is not
    // known yet has no key, so it returned above.)
    match &w.parent_work_id {
        Some(parent) => {
            sql.push_str(" AND o.parent_work_id = ?");
            binds.push(j_str(parent));
        }
        None => sql.push_str(" AND o.parent_work_id IS NULL"),
    }
    if !p.known_rivals.is_empty() {
        sql.push_str(&format!(
            " AND o.id NOT IN ({})",
            placeholders(p.known_rivals.len())
        ));
        binds.extend(p.known_rivals.iter().map(|id| j_str(id)));
    }
    sql.push(')');
    (sql, binds)
}

/// The predicate "the listing sells the planned edition", with its binds.
fn linked(p: &ListingLinkParams) -> (&'static str, Vec<DbValue>) {
    (
        "EXISTS (SELECT 1 FROM store_listings WHERE id = ? AND edition_id = ?)",
        vec![j_str(&p.listing_id), j_str(&p.edition_id)],
    )
}

/// The statements that replace what outside word alone had said of the
/// planned edition and its expression with the library's listing of it.
///
/// They run before the listing is written, so "no listing the library vouches
/// for sells it" still speaks of the others. The expression goes first and
/// each row's credits before the row itself. What an enricher found followed
/// outside word's title, so the edition is looked up again.
fn retell(p: &ListingLinkParams, now: &str) -> Vec<SqlStmt> {
    let (unchanged, unchanged_binds) = listing_unchanged(p);
    let mut out = Vec::new();
    if let Some(x) = &p.expression_retold {
        let told = "NOT EXISTS (SELECT 1 FROM store_listings l \
                    JOIN editions e ON e.id = l.edition_id \
                    WHERE e.expression_id = ? AND l.vouched = 1)";
        let gated = |mut binds: Vec<DbValue>| {
            binds.push(j_str(&x.id));
            binds.extend(unchanged_binds.clone());
            binds
        };
        out.push(sql(
            &format!(
                "DELETE FROM credits WHERE target_kind = 'expression' AND target_id = ? \
                 AND {told} AND {unchanged}"
            ),
            gated(vec![j_str(&x.id)]),
        ));
        out.push(sql(
            &format!(
                "UPDATE expressions SET language = ?, abridgement = ?, credit_key = ?, \
                 updated_at = ? WHERE id = ? AND kind = ? AND {told} AND {unchanged}"
            ),
            gated(vec![
                j_opt_str(x.language.as_deref()),
                j_str(&x.abridgement),
                j_str(&x.credit_key),
                j_str(now),
                j_str(&x.id),
                j_str(&x.kind),
            ]),
        ));
    }
    if let Some(e) = &p.edition_retold {
        let told = "NOT EXISTS (SELECT 1 FROM store_listings l \
                    WHERE l.edition_id = ? AND l.vouched = 1)";
        let gated = |mut binds: Vec<DbValue>| {
            binds.push(j_str(&e.id));
            binds.extend(unchanged_binds.clone());
            binds
        };
        out.push(sql(
            &format!(
                "DELETE FROM credits WHERE target_kind = 'edition' AND target_id = ? \
                 AND {told} AND {unchanged}"
            ),
            gated(vec![j_str(&e.id)]),
        ));
        out.push(sql(
            &format!(
                "UPDATE editions SET media_kind = ?, title = ?, subtitle = ?, \
                 published_at = ?, duration_minutes = ?, enrich_source = NULL, \
                 enrich_confidence = NULL, enrich_updated_at = NULL, cover_url = NULL, \
                 updated_at = ? WHERE id = ? AND {told} AND {unchanged}"
            ),
            gated(vec![
                j_str(&e.media_kind),
                j_str(&e.title),
                j_opt_str(e.subtitle.as_deref()),
                j_opt_str(e.published_at.as_deref()),
                j_opt_i64(e.duration_minutes),
                j_str(now),
                j_str(&e.id),
            ]),
        ));
    }
    out
}

/// Compiles `p` into its statements; the last is the outcome `SELECT`.
pub(super) fn plan_link_listing(p: &ListingLinkParams, now: &str) -> Vec<SqlStmt> {
    let mut out = Vec::new();
    let (gate, gate_binds) = creation_gate(p);
    let (is_linked, linked_binds) = linked(p);
    let (clash, clash_binds) = strong_clash(p);
    let (mut unchanged, mut unchanged_binds) = listing_unchanged(p);
    if p.outside {
        let (doubtful, binds) = doubtful(p);
        unchanged = format!("{unchanged} AND {doubtful}");
        unchanged_binds.extend(binds);
    }
    let vouched = i64::from(!p.outside);
    // A listing whose work this batch confirms is vouched for by the
    // confirmation, so one that does not take leaves both doubtful.
    let listing_vouched = i64::from(!p.outside && p.work_confirmed.is_none());

    // A work another scan confirmed first is left alone before the
    // confirmation too, so its time never reads as this batch's mark.
    let still_doubtful = if p.work_confirmed.is_some() {
        " AND vouched = 0"
    } else {
        ""
    };

    if !p.strong_keys_taken.is_empty() {
        let mut binds: Vec<DbValue> = p.strong_keys_taken.iter().map(|k| j_str(k)).collect();
        binds.extend(unchanged_binds.clone());
        out.push(sql(
            &format!(
                "DELETE FROM edition_identifiers \
                 WHERE strong_key IN ({}) AND vouched = 0 AND {unchanged}",
                placeholders(p.strong_keys_taken.len())
            ),
            binds,
        ));
    }
    for id in &p.work_identifiers_taken {
        let mut binds = vec![j_str(&id.scheme), j_str(&id.value)];
        binds.extend(unchanged_binds.clone());
        out.push(sql(
            &format!(
                "DELETE FROM work_identifiers \
                 WHERE scheme = ? AND value = ? AND vouched = 0 AND {unchanged}"
            ),
            binds,
        ));
    }

    if let Some(w) = &p.new_work {
        let mut binds = vec![
            j_str(&w.id),
            j_str(&w.kind),
            j_str(&w.title),
            j_str(&w.match_key),
            j_opt_str(w.parent_work_id.as_deref()),
            j_i64(vouched),
            j_str(now),
            j_str(now),
        ];
        binds.extend(gate_binds.clone());
        let (rivals, rival_binds) = new_rivals(p, w);
        binds.extend(rival_binds);
        out.push(sql(
            &format!(
                "INSERT INTO works (id, kind, title, match_key, parent_work_id, vouched, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, (SELECT p.id FROM works p WHERE p.id = ?), ?, ?, ? \
                 WHERE {gate} AND {rivals}"
            ),
            binds,
        ));
    }
    if let Some(x) = &p.new_expression {
        let mut binds = vec![
            j_str(&x.id),
            j_str(&x.work_id),
            j_str(&x.kind),
            j_opt_str(x.language.as_deref()),
            j_str(&x.abridgement),
            j_str(&x.credit_key),
            j_str(now),
            j_str(now),
            j_str(&x.work_id),
        ];
        binds.extend(gate_binds.clone());
        out.push(sql(
            &format!(
                "INSERT INTO expressions (id, work_id, kind, language, abridgement, credit_key, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM works WHERE id = ?) AND {gate}"
            ),
            binds,
        ));
    }
    if let Some(e) = &p.new_edition {
        let mut binds = vec![
            j_str(&e.id),
            j_str(&e.expression_id),
            j_str(&e.media_kind),
            j_str(&e.title),
            j_opt_str(e.subtitle.as_deref()),
            j_opt_str(e.published_at.as_deref()),
            j_opt_i64(e.duration_minutes),
            j_str(now),
            j_str(now),
            j_str(&e.expression_id),
        ];
        binds.extend(gate_binds);
        out.push(sql(
            &format!(
                "INSERT INTO editions (id, expression_id, media_kind, title, subtitle, published_at, duration_minutes, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM expressions WHERE id = ?) AND {gate}"
            ),
            binds,
        ));
    }
    out.extend(retell(p, now));
    // Updates to stored rows carry the listing guard too: a plan that lost
    // the listing to another writer must not fill rows it no longer sells.
    if let Some(fill) = &p.edition_fill {
        let mut binds = vec![
            j_opt_str(fill.subtitle.as_deref()),
            j_opt_str(fill.published_at.as_deref()),
            j_opt_i64(fill.duration_minutes),
            j_str(now),
            j_str(&p.edition_id),
        ];
        binds.extend(unchanged_binds.clone());
        out.push(sql(
            &format!(
                "UPDATE editions SET subtitle = COALESCE(subtitle, ?), \
                 published_at = COALESCE(published_at, ?), \
                 duration_minutes = COALESCE(duration_minutes, ?), updated_at = ? \
                 WHERE id = ? AND {unchanged}"
            ),
            binds,
        ));
    }
    if let Some(fill) = &p.expression_fill {
        let mut binds = vec![
            j_opt_str(fill.language.as_deref()),
            j_str(&fill.abridgement),
            j_str(&fill.abridgement),
            j_str(&fill.credit_key),
            j_str(&fill.credit_key),
            j_str(now),
            j_str(&fill.expression_id),
            j_str(&fill.kind),
        ];
        binds.extend(unchanged_binds.clone());
        out.push(sql(
            &format!(
                "UPDATE expressions SET language = COALESCE(language, ?), \
                 abridgement = CASE WHEN abridgement = 'unknown' AND ? <> 'unknown' THEN ? ELSE abridgement END, \
                 credit_key = CASE WHEN credit_key = '' AND ? <> '' THEN ? ELSE credit_key END, \
                 updated_at = ? \
                 WHERE id = ? AND kind = ? AND {unchanged}"
            ),
            binds,
        ));
    }
    if let Some(link) = &p.work_parent {
        let mut binds = vec![
            j_str(&link.parent_work_id),
            j_str(now),
            j_str(&link.work_id),
            j_str(&link.parent_work_id),
            j_str(&link.parent_work_id),
            j_str(&link.work_id),
        ];
        binds.extend(unchanged_binds.clone());
        // A work with episodes of its own is a show, not an episode: an
        // episode listing that matched it by identifier never moves it
        // under another show.
        out.push(sql(
            &format!(
                "UPDATE works SET parent_work_id = ?, updated_at = ? \
                 WHERE id = ? AND kind = 'podcast' AND parent_work_id IS NULL AND id <> ? \
                   AND EXISTS (SELECT 1 FROM works p WHERE p.id = ? AND p.kind = 'podcast' \
                   AND p.parent_work_id IS NULL) \
                   AND NOT EXISTS (SELECT 1 FROM works c WHERE c.parent_work_id = ?) \
                   AND {unchanged}{still_doubtful}"
            ),
            binds,
        ));
    }
    if let Some(fill) = &p.work_match_key {
        let mut binds = vec![
            j_str(&fill.match_key),
            j_str(now),
            j_str(&fill.work_id),
            j_str(&fill.match_key),
            j_str(&fill.kind),
            j_str(&fill.work_id),
        ];
        // Episodes only compete for a key within their show; books and
        // shows only among works without a parent.
        let same_show = match &fill.parent_work_id {
            Some(parent) => {
                binds.push(j_str(parent));
                " AND o.parent_work_id = ?"
            }
            None => " AND o.parent_work_id IS NULL",
        };
        binds.extend(unchanged_binds.clone());
        out.push(sql(
            &format!(
                "UPDATE works SET match_key = ?, updated_at = ? \
                 WHERE id = ? AND match_key = '' \
                   AND NOT EXISTS (SELECT 1 FROM works o WHERE o.match_key = ? \
                   AND o.kind = ? AND o.id <> ?{same_show}) AND {unchanged}{still_doubtful}"
            ),
            binds,
        ));
    }
    for id in &p.edition_identifiers {
        let mut binds = vec![
            j_str(&p.edition_id),
            j_str(&id.scheme),
            j_str(&id.value),
            j_str(&id.marketplace),
            j_str(&id.strength),
            j_opt_str(id.strong_key.as_deref()),
            j_i64(vouched),
            j_str(now),
            j_str(&p.edition_id),
        ];
        binds.extend(clash_binds.clone());
        binds.extend(unchanged_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO edition_identifiers \
                 (edition_id, scheme, value, marketplace, strength, strong_key, vouched, created_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?) AND NOT {clash} \
                 AND {unchanged}"
            ),
            binds,
        ));
    }
    for id in &p.work_identifiers {
        let mut binds = vec![
            j_str(&id.scheme),
            j_str(&id.value),
            j_str(&p.work_id),
            j_i64(vouched),
            j_str(now),
            j_str(&p.work_id),
        ];
        binds.extend(clash_binds.clone());
        binds.extend(unchanged_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO work_identifiers (scheme, value, work_id, vouched, created_at) \
                 SELECT ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM works WHERE id = ?) \
                 AND NOT {clash} AND {unchanged}"
            ),
            binds,
        ));
    }
    if p.listing_is_new {
        let mut binds = vec![
            j_str(&p.listing_id),
            j_str(&p.plugin_key),
            j_str(&p.marketplace),
            j_str(&p.product_id),
            j_str(&p.edition_id),
            j_str(&p.title),
            j_opt_str(p.categories.as_deref()),
            j_i64(listing_vouched),
            j_str(now),
            j_str(now),
            j_str(now),
            j_str(&p.edition_id),
        ];
        binds.extend(clash_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO store_listings \
                 (id, plugin_key, marketplace, product_id, edition_id, title, categories, vouched, observed_at, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?) AND NOT {clash}"
            ),
            binds,
        ));
    } else {
        if p.listing_confirmed {
            let mut binds = vec![j_str(&p.listing_id)];
            binds.extend(unchanged_binds.clone());
            out.push(sql(
                &format!(
                    "UPDATE store_listings SET categories = NULL, subtitle = NULL, \
                     authors = NULL, narrators = NULL, series = NULL, series_index = NULL, \
                     series_product_id = NULL, description = NULL, publisher = NULL, \
                     published_at = NULL, length_minutes = NULL, language = NULL, \
                     cover_url = NULL, url = NULL, rating_overall = NULL, rating_count = NULL, \
                     is_abridged = NULL, is_explicit = NULL \
                     WHERE id = ? AND vouched = 0 AND {unchanged}"
                ),
                binds,
            ));
        }
        // A listing the library vouches for keeps its text when outside
        // word names it.
        let texts = if p.outside {
            "title = CASE WHEN vouched = 1 THEN title ELSE ? END, \
             categories = CASE WHEN vouched = 1 THEN categories ELSE COALESCE(?, categories) END"
        } else {
            "title = ?, categories = COALESCE(?, categories)"
        };
        let mark = if listing_vouched == 1 {
            ", vouched = 1"
        } else {
            ""
        };
        let mut binds = vec![
            j_str(&p.edition_id),
            j_str(&p.title),
            j_opt_str(p.categories.as_deref()),
            j_str(now),
            j_str(now),
            j_str(&p.listing_id),
            j_str(&p.edition_id),
        ];
        // Only refresh the listing while it still sells the edition the
        // plan was made from; a concurrent relink turns this into a no-op
        // and the outcome into `retry`.
        let still_stored = match &p.stored_edition_id {
            Some(stored) => {
                binds.push(j_str(stored));
                " AND edition_id = ?"
            }
            None => "",
        };
        // Outside word is no observation of a listing the library vouches
        // for: only a pin still moves one here.
        let seen = if p.outside {
            binds.push(j_str(&p.edition_id));
            " AND (vouched = 0 OR edition_id <> ?)"
        } else {
            ""
        };
        binds.extend(clash_binds);
        out.push(sql(
            &format!(
                "UPDATE store_listings SET edition_id = ?, {texts}, \
                 observed_at = ?, updated_at = ?{mark} \
                 WHERE id = ? AND EXISTS (SELECT 1 FROM editions WHERE id = ?){still_stored}{seen} \
                 AND NOT {clash}"
            ),
            binds,
        ));
        // A listing moved to another edition: the files its node holdings
        // delivered belong to the edition it sold before, so none of them
        // reads as delivered any more (nor is forwarded on that proof);
        // each is asked for again for the edition it now sells. Applied
        // only once the listing sells the planned edition.
        if p.stored_edition_id
            .as_deref()
            .is_some_and(|stored| stored != p.edition_id)
        {
            let mut binds = vec![j_str(now), j_str(&p.listing_id)];
            binds.extend(linked_binds.clone());
            out.push(sql(
                &format!(
                    "UPDATE holdings SET delivered_digest = NULL, updated_at = ? \
                     WHERE listing_id = ? AND holder_kind = 'node' \
                     AND delivered_digest IS NOT NULL AND {is_linked}"
                ),
                binds,
            ));
            // An acquire still running (or failed) for one of the listing's
            // holdings no longer writes the edition it left. A no-op while
            // the listing still sells that edition (a lost race).
            if let Some(stored) = p.stored_edition_id.as_deref() {
                let (text, binds) =
                    crate::store::acquire_state_sql::clear_unfinished_state(stored, now);
                out.push(sql(&text, binds));
            }
        }
    }
    if let Some(confirmed) = &p.work_confirmed {
        out.extend(confirm_work(p, confirmed, now));
    }
    if let Some(h) = &p.holding {
        // The typed holder columns follow from the stored key; a holding is
        // only written while its account exists and is not revoked, or its
        // node still shares its books with a live credential (a branch that
        // stopped sharing, left or was revoked holds nothing here), so a
        // page or catalog batch still in flight then adds nothing back (and
        // the foreign key never aborts).
        // A key the schema does not accept writes no holding at all.
        let typed = match bookclerk_resolve::Holder::parse(&h.holder) {
            Some(bookclerk_resolve::Holder::Account(account)) => Some((
                "account",
                j_str(&p.plugin_key),
                j_str(&account),
                j_opt_str(None),
                j_opt_i64(None),
                "EXISTS (SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ? \
                 AND connection_status <> 'revoked')",
                vec![j_str(&p.plugin_key), j_str(&account)],
            )),
            Some(bookclerk_resolve::Holder::Node(node)) => Some((
                "node",
                j_opt_str(None),
                j_opt_str(None),
                j_str(&node),
                j_opt_i64(None),
                "EXISTS (SELECT 1 FROM nodes WHERE node_id = ? AND share_books = 1) \
                 AND EXISTS (SELECT 1 FROM node_credentials \
                 WHERE node_id = ? AND revoked_at IS NULL)",
                vec![j_str(&node), j_str(&node)],
            )),
            // A patron holding is an upload's: written only while the
            // person is still an active member.
            Some(bookclerk_resolve::Holder::Patron(user)) => Some((
                "patron",
                j_opt_str(None),
                j_opt_str(None),
                j_opt_str(None),
                j_i64(user),
                "EXISTS (SELECT 1 FROM users WHERE id = ? AND status = 'active')",
                vec![j_i64(user)],
            )),
            None => None,
        };
        if let Some((kind, plugin_key, account_id, node_id, user_id, holder_exists, holder_binds)) =
            typed
        {
            let mut binds = vec![
                j_str(&h.holding_id),
                j_str(&p.listing_id),
                j_str(&h.holder),
                j_str(kind),
                plugin_key,
                account_id,
                node_id,
                user_id,
                j_str(&h.entitlement),
                j_opt_str(h.access.as_deref()),
                j_opt_str(h.purchased_at.as_deref()),
                j_str(now),
                j_str(now),
            ];
            binds.extend(holder_binds);
            binds.extend(linked_binds.clone());
            out.push(sql(
                &format!(
                    "INSERT OR IGNORE INTO holdings \
                     (id, listing_id, holder, holder_kind, plugin_key, account_id, node_id, \
                      user_id, entitlement, access, purchased_at, created_at, updated_at) \
                     SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, COALESCE(?, 'available'), ?, ?, ? \
                     WHERE {holder_exists} AND {is_linked}"
                ),
                binds,
            ));
        }
        out.push(sql(
            // Only a scan reports access; any other write keeps the stored
            // one in the same statement, so a scan that commits first is
            // never undone.
            "UPDATE holdings SET entitlement = COALESCE(?, entitlement), \
             access = COALESCE(?, access), \
             purchased_at = COALESCE(?, purchased_at), updated_at = ? \
             WHERE listing_id = ? AND holder = ?",
            vec![
                // A write that reports no access is not a scan, so it does
                // not know the terms either: the stored entitlement stays.
                j_opt_str(h.access.as_ref().map(|_| h.entitlement.as_str())),
                j_opt_str(h.access.as_deref()),
                j_opt_str(h.purchased_at.as_deref()),
                j_str(now),
                j_str(&p.listing_id),
                j_str(&h.holder),
            ],
        ));
    }
    for conflict in &p.conflicts {
        let mut binds = vec![
            j_str(&p.listing_id),
            j_str(&conflict.kind),
            j_str(&conflict.subject_ids),
            j_str(now),
            j_str(now),
        ];
        binds.extend(linked_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO resolution_conflicts \
                 (listing_id, kind, subject_ids, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ? WHERE {is_linked}"
            ),
            binds,
        ));
    }
    for event in &p.events {
        let mut binds = vec![
            j_str(&event.id),
            j_str(&event.event_type),
            j_i64(1),
            j_str(now),
            j_str(&event.account_id),
            j_str(&event.source),
            j_str(&p.listing_id),
            j_str(""),
            j_str(&event.dedup_key),
            j_str(&event.payload),
            j_str(&event.ordering_key),
            j_str(now),
            j_str(&crate::store::current_trace_parent()),
            j_str(&event.account_id),
            j_str(&event.source),
            j_str(&event.event_type),
            j_str(&event.dedup_key),
        ];
        // `holding_added` is published only by the batch whose insert made
        // the holding: a concurrent writer's insert wins the `UNIQUE`, and
        // its own event names its own id.
        let held = if let (HOLDING_ADDED, Some(h)) = (event.event_type.as_str(), &p.holding) {
            binds.push(j_str(&h.holding_id));
            " AND EXISTS (SELECT 1 FROM holdings WHERE id = ?)"
        } else {
            ""
        };
        binds.extend(linked_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO domain_events (\
                    id, event_type, schema_version, occurred_at, account_id, source, \
                    correlation_id, causation_id, dedup_key, payload, ordering_key, \
                    dispatch_state, created_at, wake_pending, trace_parent\
                 ) SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, 1, ? \
                 WHERE NOT EXISTS (\
                    SELECT 1 FROM domain_events \
                    WHERE queue_name = 'core.events' AND account_id = ? AND source = ? \
                      AND event_type = ? AND dedup_key = ?\
                 ){held} AND {is_linked}"
            ),
            binds,
        ));
    }
    if let Some(marked_at) = &p.taste_mark {
        // An upsert pair, as `store::taste_rows` marks a listing's work:
        // the mark takes a new token, so a refresh that read it before
        // this write leaves it.
        let token = uuid::Uuid::new_v4().simple().to_string();
        let held = "SELECT x.work_id FROM editions e \
             JOIN expressions x ON x.id = e.expression_id \
             JOIN taste_work_rows t ON t.work_id = x.work_id \
             WHERE e.id = ? AND t.held = 1";
        let mut binds = vec![j_str(marked_at), j_str(&token), j_str(&p.edition_id)];
        binds.extend(linked_binds.clone());
        out.push(sql(
            &format!(
                "UPDATE taste_row_marks SET marked_at = ?, token = ? \
                 WHERE work_id IN ({held}) AND {is_linked}"
            ),
            binds,
        ));
        let mut binds = vec![j_str(marked_at), j_str(&token), j_str(&p.edition_id)];
        binds.extend(linked_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO taste_row_marks (work_id, marked_at, token) \
                 SELECT x.work_id, ?, ? FROM editions e \
                 JOIN expressions x ON x.id = e.expression_id \
                 JOIN taste_work_rows t ON t.work_id = x.work_id \
                 WHERE e.id = ? AND t.held = 1 AND {is_linked}"
            ),
            binds,
        ));
    }
    let mut outcome_binds = linked_binds;
    let confirmed = if let Some(confirmed) = &p.work_confirmed {
        let (here, binds) = confirmed_here(confirmed, now);
        outcome_binds.extend(binds);
        format!(" AND {here}")
    } else {
        String::new()
    };
    out.push(sql(
        &format!(
            "SELECT CASE WHEN {is_linked}{confirmed} THEN '{ok}' ELSE '{retry}' END AS status",
            ok = atomic_status::OK,
            retry = atomic_status::RETRY,
        ),
        outcome_binds,
    ));
    out
}

/// Which entity table an identity statement addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityTable {
    /// `contributors`, found through `credits`.
    Contributor,
    /// `series`, found through `series_entries`.
    Series,
}

impl EntityTable {
    /// The `entity_merges.kind` value.
    #[must_use]
    pub fn kind(self) -> &'static str {
        match self {
            Self::Contributor => "contributor",
            Self::Series => "series",
        }
    }

    /// The entity table.
    #[must_use]
    pub fn table(self) -> &'static str {
        match self {
            Self::Contributor => "contributors",
            Self::Series => "series",
        }
    }

    /// The store-id table.
    #[must_use]
    pub fn identifiers(self) -> &'static str {
        match self {
            Self::Contributor => "contributor_identifiers",
            Self::Series => "series_identifiers",
        }
    }

    /// The entity id column of the store-id table and of the rows that
    /// reference it.
    #[must_use]
    pub fn column(self) -> &'static str {
        match self {
            Self::Contributor => "contributor_id",
            Self::Series => "series_id",
        }
    }
}

/// The statements that carry out the merge `merge_id` (its
/// `entity_merges` row, written earlier in the batch): move the loser's
/// credits (or entries) and store ids to the survivor, re-point earlier
/// merges into the loser, and delete the loser. Without that row they
/// change nothing.
///
/// # Arguments
///
/// * `table` - What was merged, the row's `kind`.
/// * `merge_id` - The row's id.
pub(super) fn entity_merge_moves(table: EntityTable, merge_id: &str) -> Vec<SqlStmt> {
    let column = table.column();
    let loser = "(SELECT loser_id FROM entity_merges WHERE id = ?)";
    let survivor = "(SELECT survivor_id FROM entity_merges WHERE id = ?)";
    let moved = match table {
        EntityTable::Contributor => sql(
            "INSERT OR IGNORE INTO credits \
             (target_kind, target_id, contributor_id, role, position, created_at) \
             SELECT cr.target_kind, cr.target_id, m.survivor_id, cr.role, cr.position, \
                    cr.created_at \
             FROM credits cr JOIN entity_merges m ON m.loser_id = cr.contributor_id \
             WHERE m.id = ?",
            vec![j_str(merge_id)],
        ),
        EntityTable::Series => sql(
            "INSERT OR IGNORE INTO series_entries \
             (series_id, work_id, language, position, sort_position, created_at) \
             SELECT m.survivor_id, se.work_id, se.language, se.position, se.sort_position, \
                    se.created_at \
             FROM series_entries se JOIN entity_merges m ON m.loser_id = se.series_id \
             WHERE m.id = ?",
            vec![j_str(merge_id)],
        ),
    };
    let referencing = match table {
        EntityTable::Contributor => "credits",
        EntityTable::Series => "series_entries",
    };
    vec![
        moved,
        sql(
            &format!("DELETE FROM {referencing} WHERE {column} IN {loser}"),
            vec![j_str(merge_id)],
        ),
        sql(
            &format!(
                "UPDATE {ids} SET {column} = {survivor} WHERE {column} IN {loser}",
                ids = table.identifiers()
            ),
            vec![j_str(merge_id), j_str(merge_id)],
        ),
        sql(
            "UPDATE entity_merges SET survivor_id = \
             (SELECT m.survivor_id FROM entity_merges m WHERE m.id = ?) \
             WHERE kind = ? AND survivor_id IN \
             (SELECT m.loser_id FROM entity_merges m WHERE m.id = ?)",
            vec![j_str(merge_id), j_str(table.kind()), j_str(merge_id)],
        ),
        sql(
            &format!("DELETE FROM {} WHERE id IN {loser}", table.table()),
            vec![j_str(merge_id)],
        ),
    ]
}

/// The ways one listing's series or contributor can be found, as SQL
/// scalar subqueries with their binds (see [`ContributorRow`]).
///
/// [`ContributorRow`]: crate::library_link::ContributorRow
struct EntityLookup {
    /// Which table.
    table: EntityTable,
    /// The entity the store id names, when there is a store id.
    identified: Option<(String, Vec<DbValue>)>,
    /// The entity of a credit (or entry) on the same work with the same
    /// cleaned name.
    on_work: (String, Vec<DbValue>),
    /// The row made for the listing, when it exists.
    made: (String, Vec<DbValue>),
}

impl EntityLookup {
    /// The lookups for one row.
    fn new(
        table: EntityTable,
        id: &str,
        name_key: &str,
        work_id: &str,
        store_id: Option<&crate::library_link::EntityStoreIdRow>,
        authors_only: bool,
    ) -> Self {
        let identified = store_id.map(|sid| {
            (
                format!(
                    "(SELECT {column} FROM {ids} \
                     WHERE scheme = ? AND marketplace = ? AND value = ?)",
                    column = table.column(),
                    ids = table.identifiers(),
                ),
                vec![
                    j_str(&sid.scheme),
                    j_str(&sid.marketplace),
                    j_str(&sid.value),
                ],
            )
        });
        let on_work = match table {
            // Any credit on the work, its expressions or its editions; as an
            // author only, when the row asks (a fixed literal, so the batch
            // stays within the smallest payload limits).
            EntityTable::Contributor => (
                format!(
                    "(SELECT cr.contributor_id FROM credits cr \
                     JOIN contributors c ON c.id = cr.contributor_id \
                     WHERE c.name_key = ? AND (\
                        (cr.target_kind = 'work' AND cr.target_id = ?) \
                        OR (cr.target_kind = 'expression' AND cr.target_id IN \
                            (SELECT id FROM expressions WHERE work_id = ?)) \
                        OR (cr.target_kind = 'edition' AND cr.target_id IN \
                            (SELECT e.id FROM editions e \
                             JOIN expressions x ON x.id = e.expression_id \
                             WHERE x.work_id = ?))\
                     ){} ORDER BY cr.contributor_id LIMIT 1)",
                    if authors_only {
                        " AND cr.role='author'"
                    } else {
                        ""
                    }
                ),
                vec![
                    j_str(name_key),
                    j_str(work_id),
                    j_str(work_id),
                    j_str(work_id),
                ],
            ),
            EntityTable::Series => (
                "(SELECT se.series_id FROM series_entries se \
                 JOIN series s ON s.id = se.series_id \
                 WHERE s.name_key = ? AND se.work_id = ? \
                 ORDER BY se.series_id LIMIT 1)"
                    .to_string(),
                vec![j_str(name_key), j_str(work_id)],
            ),
        };
        let made = (
            format!("(SELECT id FROM {} WHERE id = ?)", table.table()),
            vec![j_str(id)],
        );
        Self {
            table,
            identified,
            on_work,
            made,
        }
    }

    /// `COALESCE` of `parts` with their binds in order.
    fn coalesce(parts: &[&(String, Vec<DbValue>)]) -> (String, Vec<DbValue>) {
        let sql = parts
            .iter()
            .map(|(sql, _)| sql.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let binds = parts.iter().flat_map(|(_, b)| b.iter().cloned()).collect();
        (format!("COALESCE({sql})"), binds)
    }

    /// The entity rows that reference it use: the store id's, else the
    /// shared work's, else the row made for the listing.
    fn chosen(&self) -> (String, Vec<DbValue>) {
        match &self.identified {
            Some(identified) => Self::coalesce(&[identified, &self.on_work, &self.made]),
            None => Self::coalesce(&[&self.on_work, &self.made]),
        }
    }

    /// The entity a new store id is attached to: the shared work's, else
    /// the row made for the listing.
    fn attached(&self) -> (String, Vec<DbValue>) {
        Self::coalesce(&[&self.on_work, &self.made])
    }

    /// The statements that merge the shared work's entity into the store
    /// id's when the two differ, under `merge_id`: record the merge, move
    /// the loser's credits (or entries) and store ids, re-point earlier
    /// merges into the loser, and delete the loser.
    ///
    /// Nothing merges unless `gate`, a condition with its binds, holds.
    fn merge(&self, merge_id: &str, now: &str, gate: &(&str, Vec<DbValue>)) -> Vec<SqlStmt> {
        let Some(identified) = &self.identified else {
            return Vec::new();
        };
        let (work_sql, work_binds) = &self.on_work;
        let (id_sql, id_binds) = identified;
        let mut binds = vec![j_str(merge_id), j_str(self.table.kind())];
        binds.extend(work_binds.iter().cloned());
        binds.extend(id_binds.iter().cloned());
        binds.push(j_str(now));
        binds.extend(work_binds.iter().cloned());
        binds.extend(id_binds.iter().cloned());
        binds.extend(work_binds.iter().cloned());
        binds.extend(id_binds.iter().cloned());
        let (gate, gate_binds) = gate;
        binds.extend(gate_binds.iter().cloned());
        let mut out = vec![sql(
            &format!(
                "INSERT OR IGNORE INTO entity_merges \
                 (id, kind, loser_id, survivor_id, merged_at) \
                 SELECT ?, ?, {work_sql}, {id_sql}, ? \
                 WHERE {work_sql} IS NOT NULL AND {id_sql} IS NOT NULL \
                   AND {work_sql} <> {id_sql}{gate}"
            ),
            binds,
        )];
        out.extend(entity_merge_moves(self.table, merge_id));
        out
    }

    /// The guard that the listing's own row is made: no stored entity is
    /// found by store id or shared work.
    fn unfound(&self) -> (String, Vec<DbValue>) {
        let mut parts = Vec::new();
        let mut binds = Vec::new();
        if let Some((sql, b)) = &self.identified {
            parts.push(format!("{sql} IS NULL"));
            binds.extend(b.iter().cloned());
        }
        parts.push(format!("{} IS NULL", self.on_work.0));
        binds.extend(self.on_work.1.iter().cloned());
        (parts.join(" AND "), binds)
    }

    /// Attaches `store_id` to [`Self::attached`] when that exists and
    /// `gate`, a condition with its binds, holds.
    fn attach(
        &self,
        store_id: &crate::library_link::EntityStoreIdRow,
        now: &str,
        gate: &(&str, Vec<DbValue>),
    ) -> SqlStmt {
        let (entity, entity_binds) = self.attached();
        let mut binds = entity_binds.clone();
        binds.extend([
            j_str(&store_id.scheme),
            j_str(&store_id.marketplace),
            j_str(&store_id.value),
            j_str(now),
        ]);
        binds.extend(entity_binds);
        let (gate, gate_binds) = gate;
        binds.extend(gate_binds.iter().cloned());
        sql(
            &format!(
                "INSERT OR IGNORE INTO {ids} \
                 ({column}, scheme, marketplace, value, created_at) \
                 SELECT {entity}, ?, ?, ?, ? WHERE {entity} IS NOT NULL{gate}",
                ids = self.table.identifiers(),
                column = self.table.column(),
            ),
            binds,
        )
    }
}

/// Compiles `p` into idempotent writes; the last is the outcome `SELECT`.
///
/// Each series and contributor is found the way [`ContributorRow`]
/// describes, all in SQL so the batch needs no read first: a store id
/// whose entity differs from the shared work's merges the two (the store
/// id's survives), the listing's own row is made only when neither is
/// found, the credits and entries reference the entity found, and a new
/// store id is attached to it.
///
/// [`ContributorRow`]: crate::library_link::ContributorRow
pub(super) fn plan_write_credits(p: &CreditBatchParams, now: &str) -> Vec<SqlStmt> {
    let mut out = Vec::new();
    let gate = match &p.unless_vouched {
        Some(work) => (
            " AND EXISTS (SELECT 1 FROM works WHERE id = ? AND vouched = 0)",
            vec![j_str(work)],
        ),
        None => ("", Vec::new()),
    };
    let (unvouched, unvouched_binds) = &gate;
    let contributor = |id: &str| p.contributors.iter().find(|c| c.id == id);
    let contributor_lookup = |c: &crate::library_link::ContributorRow| {
        EntityLookup::new(
            EntityTable::Contributor,
            &c.id,
            &c.name_key,
            &c.work_id,
            c.store_id.as_ref(),
            c.authors_only,
        )
    };
    for c in &p.contributors {
        let lookup = contributor_lookup(c);
        if let Some(merge_id) = &c.merge_id {
            out.extend(lookup.merge(merge_id, now, &gate));
        }
        let (unfound, unfound_binds) = lookup.unfound();
        let mut binds = vec![
            j_str(&c.id),
            j_str(&c.name),
            j_str(&c.sort_name),
            j_str(&c.name_key),
            j_str(now),
        ];
        binds.extend(unfound_binds);
        // Made only for a contributor this batch credits.
        if p.credits.iter().any(|cr| cr.contributor_id == c.id) {
            out.push(sql(
                &format!(
                    "INSERT OR IGNORE INTO contributors (id, name, sort_name, name_key, created_at) \
                     SELECT ?, ?, ?, ?, ? WHERE {unfound}"
                ),
                binds,
            ));
        }
    }
    for cr in &p.credits {
        let (chosen, chosen_binds) = match contributor(&cr.contributor_id) {
            Some(c) => contributor_lookup(c).chosen(),
            None => (
                "(SELECT id FROM contributors WHERE id = ?)".to_string(),
                vec![j_str(&cr.contributor_id)],
            ),
        };
        let mut binds = vec![j_str(&cr.target_kind), j_str(&cr.target_id)];
        binds.extend(chosen_binds.iter().cloned());
        binds.extend([j_str(&cr.role), j_i64(cr.position), j_str(now)]);
        binds.extend(chosen_binds);
        binds.extend(unvouched_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO credits \
                 (target_kind, target_id, contributor_id, role, position, created_at) \
                 SELECT ?, ?, {chosen}, ?, ?, ? WHERE {chosen} IS NOT NULL{unvouched}"
            ),
            binds,
        ));
    }
    for c in p.contributors.iter().filter(|c| c.attach) {
        if let Some(store_id) = &c.store_id {
            out.push(contributor_lookup(c).attach(store_id, now, &gate));
        }
    }
    let one_series = |id: &str| p.series.iter().find(|s| s.id == id);
    let series_lookup = |s: &crate::library_link::SeriesRow| {
        EntityLookup::new(
            EntityTable::Series,
            &s.id,
            &s.name_key,
            &s.work_id,
            s.store_id.as_ref(),
            false,
        )
    };
    for s in &p.series {
        let lookup = series_lookup(s);
        if let Some(merge_id) = &s.merge_id {
            out.extend(lookup.merge(merge_id, now, &gate));
        }
        if p.series_entries.iter().any(|e| e.series_id == s.id) {
            let (unfound, unfound_binds) = lookup.unfound();
            let mut binds = vec![j_str(&s.id), j_str(&s.name), j_str(&s.name_key), j_str(now)];
            binds.extend(unfound_binds);
            out.push(sql(
                &format!(
                    "INSERT OR IGNORE INTO series (id, name, name_key, created_at) \
                     SELECT ?, ?, ?, ? WHERE {unfound}"
                ),
                binds,
            ));
        }
    }
    for e in &p.series_entries {
        let (chosen, chosen_binds) = match one_series(&e.series_id) {
            Some(s) => series_lookup(s).chosen(),
            None => (
                "(SELECT id FROM series WHERE id = ?)".to_string(),
                vec![j_str(&e.series_id)],
            ),
        };
        let mut binds = chosen_binds.clone();
        binds.extend([
            j_str(&e.work_id),
            j_str(&e.language),
            j_opt_str(e.position.as_deref()),
            j_opt_f64(e.sort_position),
            j_str(now),
        ]);
        binds.extend(chosen_binds);
        binds.push(j_str(&e.work_id));
        binds.extend(unvouched_binds.clone());
        out.push(sql(
            &format!(
                "INSERT OR IGNORE INTO series_entries \
                 (series_id, work_id, language, position, sort_position, created_at) \
                 SELECT {chosen}, ?, ?, ?, ?, ? \
                 WHERE {chosen} IS NOT NULL \
                   AND EXISTS (SELECT 1 FROM works WHERE id = ?){unvouched}"
            ),
            binds,
        ));
    }
    for s in p.series.iter().filter(|s| s.attach) {
        if let Some(store_id) = &s.store_id {
            out.push(series_lookup(s).attach(store_id, now, &gate));
        }
    }
    for event in &p.events {
        // The event names its edition in its ordering key, and is written
        // only while some listing of any edition of that edition's work is
        // held: credits and series of a catalog listing for an unheld
        // edition can still change a work held through a sibling edition.
        out.push(sql(
            "INSERT OR IGNORE INTO domain_events (\
                id, event_type, schema_version, occurred_at, account_id, source, \
                correlation_id, causation_id, dedup_key, payload, ordering_key, \
                dispatch_state, created_at, wake_pending, trace_parent\
             ) SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, 1, ? \
             WHERE NOT EXISTS (\
                SELECT 1 FROM domain_events \
                WHERE queue_name = 'core.events' AND account_id = ? AND source = ? \
                  AND event_type = ? AND dedup_key = ?\
             ) AND EXISTS (\
                SELECT 1 FROM holdings WHERE listing_id IN (\
                    SELECT id FROM store_listings WHERE edition_id IN (\
                        SELECT id FROM editions WHERE expression_id IN (\
                            SELECT id FROM expressions WHERE work_id IN (\
                                SELECT work_id FROM expressions WHERE id IN (\
                                    SELECT expression_id FROM editions WHERE id = ?\
                                )\
                            )\
                        )\
                    )\
                )\
             )",
            vec![
                j_str(&event.id),
                j_str(&event.event_type),
                j_i64(1),
                j_str(now),
                j_str(&event.account_id),
                j_str(&event.source),
                j_str(&event.ordering_key),
                j_str(""),
                j_str(&event.dedup_key),
                j_str(&event.payload),
                j_str(&event.ordering_key),
                j_str(now),
                j_str(&crate::store::current_trace_parent()),
                j_str(&event.account_id),
                j_str(&event.source),
                j_str(&event.event_type),
                j_str(&event.dedup_key),
                j_str(&event.ordering_key),
            ],
        ));
    }
    out.push(sql(
        &format!("SELECT '{ok}' AS status", ok = atomic_status::OK),
        Vec::new(),
    ));
    out
}
