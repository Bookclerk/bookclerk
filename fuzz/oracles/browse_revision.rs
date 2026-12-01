//! Compare conditional Library reads with a model that enumerates issuable tokens.
//! The first line gives the current revision, number of history rows, distinct
//! work IDs, and optional missing row offset (0 is current). The second line
//! supplies the trusted context. All remaining bytes supply the raw `since`
//! token, including any whitespace. A one-line input is itself a raw token.

use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Included};

use bookclerk_library::{reconcile_browse_revision, BrowseRevisionDecision};

/// Generates bounded history with unsorted, repeated IDs and an unrelated
/// future row. Empty rows are representable independently of missing rows.
fn history(
    current: i64,
    rows: u16,
    distinct: u16,
    missing: Option<u16>,
) -> BTreeMap<i64, Vec<String>> {
    let mut history = BTreeMap::new();
    for offset in 0..rows {
        if let Some(revision) = current.checked_sub(i64::from(offset)) {
            history.insert(revision, Vec::new());
        }
    }
    if rows > 0 {
        for id in (0..distinct).rev() {
            for offset in [id % rows, (id + 1) % rows] {
                if let Some(row) = current
                    .checked_sub(i64::from(offset))
                    .and_then(|revision| history.get_mut(&revision))
                {
                    row.push(format!("work-{id}"));
                }
            }
        }
    }
    if let Some(revision) = missing.and_then(|offset| current.checked_sub(i64::from(offset))) {
        history.remove(&revision);
    }
    if let Some(future) = current.checked_add(1) {
        history.insert(future, vec!["future-work".to_owned()]);
    }
    history
}

/// Models the possible issued spellings and compares the number of retained
/// rows with the interval length before sorting and collapsing the results.
fn expected(
    token: &str,
    context: &str,
    current: i64,
    history: &BTreeMap<i64, Vec<String>>,
) -> BrowseRevisionDecision {
    use BrowseRevisionDecision::{Changed, Replace, Unchanged};
    let Some((prefix, suffix)) = token.rsplit_once('.') else {
        return Replace;
    };
    if prefix != context || current < 0 {
        return Replace;
    }
    if suffix == current.to_string() {
        return Unchanged;
    }
    let earliest = (current - 128).max(0);
    let Some(previous) = (earliest..current).find(|rev| rev.to_string() == suffix) else {
        return Replace;
    };
    let rows = history.range((Excluded(previous), Included(current)));
    if i64::try_from(rows.clone().count()) != Ok(current - previous) {
        return Replace;
    }
    let mut ids: Vec<_> = rows.flat_map(|(_, ids)| ids.iter().cloned()).collect();
    ids.sort_unstable();
    ids.dedup();
    if (1..=200).contains(&ids.len()) {
        Changed(ids)
    } else {
        Replace
    }
}

/// Checks the exact decision and ordered IDs. Returns true for a usable token.
pub fn check(input: &[u8]) -> bool {
    let text = String::from_utf8_lossy(input);
    let mut lines = text.splitn(3, '\n');
    let mut layout = lines.next().unwrap_or_default().split_ascii_whitespace();
    let context = lines.next().unwrap_or("scope");
    let token = lines.next().unwrap_or(&text);
    let current = layout.next().and_then(|s| s.parse().ok()).unwrap_or(3);
    let mut number = || layout.next().and_then(|s| s.parse::<u16>().ok());
    let rows = number().unwrap_or(2).min(130);
    let distinct = number().unwrap_or(4).min(202);
    let history = history(current, rows, distinct, number());
    let decision = reconcile_browse_revision(token, context, current, &history);
    assert_eq!(decision, expected(token, context, current, &history));
    decision != BrowseRevisionDecision::Replace
}
