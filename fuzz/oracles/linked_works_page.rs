//! Independent checks of linked Library pagination, attachments and search.
//! A leading question mark selects the linked search grammar and matcher.
//! An initial @ selects attachments, followed by the fixture size and raw
//! comma-separated work IDs. Other inputs supply a sort, limit, ownership
//! filter and works before a newline, then an optional caller-supplied cursor.

#[path = "linked_works_search.rs"]
mod search;

/// Returns which fixture works matched a decoded search query, after checking
/// the production parser, matcher and filtered pagination against the oracle.
pub fn search_membership(input: &[u8]) -> u8 {
    search::check(input)
}

use bookclerk_library::control_plane::{WindowEntry, WindowEntryEdition, WindowSnapshot};
use bookclerk_library::{LibraryError, WorkSort};
use bookclerk_node_proto::{Availability, CatalogMetadata, LookupEdition, LookupFormat};

/// Sort tag on the wire and the corresponding public Library sort.
const SORTS: [(&str, WorkSort); 6] = [
    ("title", WorkSort::Title),
    ("author", WorkSort::Author),
    ("added", WorkSort::Added),
    ("series", WorkSort::Series),
    ("purchased", WorkSort::Purchased),
    ("length", WorkSort::Length),
];

/// Metadata shared by the fixture templates; the two Rain titles tie after
/// article removal. One edition's longer sibling determines its length order.
fn metadata(kind: usize) -> CatalogMetadata {
    let (title, author, series, position, minutes) = [
        ("The Rain", "Ada Gale", None, None, Some(4)),
        (
            "Rain",
            "Bea Able, Deb Gale",
            Some("Orbit"),
            Some("Book 10"),
            Some(7),
        ),
        ("An Iris", "Cy Able", Some("orbit"), Some("#2"), None),
        (" A BRÄNCH ", "", Some("Atlas"), None, Some(-1)),
    ][kind];
    CatalogMetadata {
        title: title.into(),
        authors: Some(author.into()),
        series: series.map(str::to_owned),
        series_index: position.map(str::to_owned),
        length_minutes: minutes,
        ..Default::default()
    }
}

/// Expected wire fields for these four templates, written independently of
/// the host's title, author, series and duration key builders.
fn reference_key(sort: WorkSort, kind: usize, id: &str) -> [String; 3] {
    let primary = match sort {
        WorkSort::Title | WorkSort::Added | WorkSort::Purchased => "",
        WorkSort::Author => ["gale, ada", "able, bea", "able, cy", ""][kind],
        WorkSort::Series => [
            "1",
            "0orbit\u{1}0000000010",
            "0orbit\u{1}0000000002",
            "0atlas\u{1}~",
        ][kind],
        WorkSort::Length => [
            "9223372036854775795", // 12 minutes
            "9223372036854775800", // 7 minutes
            "9223372036854775807", // unknown
            "9223372036854775807", // negative
        ][kind],
    };
    let title = ["rain", "rain", "iris", "bränch"][kind];
    [primary.to_owned(), title.to_owned(), id.to_owned()]
}

/// Builds one entry through the same public types the linked inventory uses.
fn entry(kind: usize, key: &str, yours: bool) -> WindowEntry {
    let edition = WindowEntryEdition {
        parent_library_id: "other".into(),
        owner_origin: "https://other.example".into(),
        edition: LookupEdition {
            store: "shop".into(),
            marketplace: "us".into(),
            product_id: key.into(),
            availability: Availability::Owned,
            formats: vec![LookupFormat::Audio],
            metadata: metadata(kind),
        },
        yours,
        copy: None,
        work_ref: key.into(),
    };
    let mut editions = vec![edition];
    if kind == 0 {
        let mut longer = editions[0].clone();
        longer.edition.product_id.push_str("-long");
        longer.edition.metadata.length_minutes = Some(12);
        editions.push(longer);
    }
    WindowEntry {
        key: key.into(),
        work_id: None,
        editions,
    }
}

/// Reads the documented JSON array shape without the host's cursor types.
fn read_cursor(text: &str, tag: &str) -> Option<[String; 3]> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let [sort, fields] = value.as_array()?.as_slice() else {
        return None;
    };
    let [primary, title, entry] = fields.as_array()?.as_slice() else {
        return None;
    };
    (sort.as_str()? == tag).then_some([
        primary.as_str()?.to_owned(),
        title.as_str()?.to_owned(),
        entry.as_str()?.to_owned(),
    ])
}

/// Compares complete entries with a scan of a local/remote inventory. Unknown
/// IDs count toward the limit, and only a local work ID can match an attachment.
fn check_attachments(input: &[u8]) -> bool {
    let (size, raw) = input.split_first().unwrap_or((&0, &[]));
    let selector = String::from_utf8_lossy(raw);
    let mut requested: Vec<_> = selector
        .split_terminator(',')
        .filter(|id| !id.is_empty())
        .collect();
    requested.sort_unstable();
    requested.dedup();

    let mut inventory = vec![entry(3, "edition:other/shop/remote-only", true)];
    for id in (0..*size)
        .rev()
        .map(|n| n.to_string())
        .chain(["Ω".to_string(), " x ".to_string()])
    {
        let mut work = entry(inventory.len() % 4, &format!("work:{id}"), true);
        work.work_id = Some(id);
        inventory.push(work);
    }
    let snapshot = WindowSnapshot::from_entries(1, inventory.clone());
    let result = snapshot.attachments(&selector);
    if requested.len() > 200 {
        assert!(matches!(result, Err(LibraryError::Invalid(_))));
        return false;
    }
    inventory.retain(|work| {
        work.work_id
            .as_ref()
            .is_some_and(|id| requested.binary_search(&id.as_str()).is_ok())
    });
    inventory.sort_unstable_by(|a, b| a.work_id.cmp(&b.work_id));
    let selected =
        result.unwrap_or_else(|err| panic!("valid attachment selection was rejected: {err}"));
    assert_eq!(selected, inventory);
    true
}

/// Checks search results, exact attachment selection or independently ordered
/// pages and continuations. Returns whether the selected HTTP input is valid.
pub fn check(input: &[u8]) -> bool {
    if let Some(query) = input.strip_prefix(b"?") {
        search_membership(query);
        return true;
    }
    if let Some(raw) = input.strip_prefix(b"@") {
        return check_attachments(raw);
    }
    let mut parts = input.splitn(2, |&b| b == b'\n');
    let layout = parts.next().unwrap_or_default();
    let (tag, sort) = SORTS[usize::from(layout.first().copied().unwrap_or(0)) % SORTS.len()];
    let limit = usize::from(layout.get(1).copied().unwrap_or(1));
    let owned_only = layout.get(2).is_some_and(|byte| byte & 1 != 0);
    let mut entries = Vec::new();
    let mut expected = Vec::new();
    for (i, &selector) in layout.iter().skip(3).take(212).enumerate() {
        let key = format!("work:{i:03}");
        let kind = usize::from(selector % 4);
        let yours = selector & 4 != 0;
        entries.push(entry(kind, &key, yours));
        if !owned_only || yours {
            expected.push(reference_key(sort, kind, &key));
        }
    }
    expected.sort();
    let snapshot = WindowSnapshot::from_entries(1, entries);
    let page = |after: Option<&str>| {
        snapshot.page(sort, after, limit, |work| {
            !owned_only || work.editions.iter().any(|edition| edition.yours)
        })
    };
    let check_page = |rows: &[WindowEntry], next: Option<&str>, suffix: &[[String; 3]]| {
        let end = suffix.len().min(limit.clamp(1, 200));
        assert_eq!(
            rows.iter().map(|row| &row.key).collect::<Vec<_>>(),
            suffix[..end].iter().map(|key| &key[2]).collect::<Vec<_>>()
        );
        if end < suffix.len() {
            let cursor = next.and_then(|token| read_cursor(token, tag));
            assert_eq!(cursor.as_ref(), Some(&suffix[end - 1]));
        } else {
            assert!(next.is_none(), "unexpected continuation on the final page");
        }
        end
    };

    let mut after = None;
    let mut remaining = expected.as_slice();
    loop {
        let (rows, next) = page(after.as_deref())
            .unwrap_or_else(|err| panic!("issued cursor was rejected: {err}"));
        let n = check_page(&rows, next.as_deref(), remaining);
        remaining = &remaining[n..];
        if next.is_none() {
            break;
        }
        after = next;
    }

    let Some(raw) = parts.next() else { return true };
    let token = String::from_utf8_lossy(raw);
    let result = page(Some(&token));
    if let Some(key) = read_cursor(&token, tag) {
        let (rows, next) =
            result.unwrap_or_else(|err| panic!("valid external cursor was rejected: {err}"));
        let start = expected.iter().take_while(|item| *item <= &key).count();
        check_page(&rows, next.as_deref(), &expected[start..]);
        true
    } else {
        assert!(matches!(result, Err(LibraryError::Invalid(_))));
        false
    }
}
