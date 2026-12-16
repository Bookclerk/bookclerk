//! The cached merge of linked libraries' books that the Library pages
//! through.
//!
//! The store keeps the latest [`WindowSnapshot`] for its clones; the
//! control plane's window books module builds it from the linked
//! inventory and pages it.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_node_proto::{LookupEdition, LookupFormat, WindowCopy};

use crate::error::{LibraryError, Result};

/// Merged edition groups indexed by entry key and local work for paged reads.
pub struct WindowSnapshot {
    /// Monotonic revision of the links and the entries read.
    pub revision: i64,
    /// Keysets for the Library's sort orders, populated when each is first used.
    #[doc(hidden)]
    pub orders: [std::sync::OnceLock<Vec<WindowOrderKey>>; 6],
    /// Active linked libraries and origins used to build this cached inventory.
    #[doc(hidden)]
    pub origins: BTreeMap<String, String>,
    /// Merged entries by stable identity. The entry set is fixed after
    /// construction so every sort index describes the same books.
    entries: BTreeMap<String, WindowEntry>,
}

/// The selected sort value, its secondary title, and the final stable identity.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[doc(hidden)]
pub struct WindowOrderKey(
    /// Primary order value, in ascending comparison order.
    String,
    /// Title key breaks ties in the selected order.
    String,
    /// Entry identity makes each cursor unique.
    String,
);

impl WindowOrderKey {
    /// Builds the same order the Library uses for a remote entry. Remote
    /// works without a date keep their title order in either date view.
    fn of(entry: &WindowEntry, sort: crate::WorkSort) -> Self {
        use crate::WorkSort;
        let first = entry.editions.first().map(|held| &held.edition.metadata);
        let title = crate::sort_title(entry.title());
        let value = match sort {
            WorkSort::Title | WorkSort::Added | WorkSort::Purchased => String::new(),
            WorkSort::Author => {
                let first = first
                    .and_then(|meta| meta.authors.as_deref())
                    .unwrap_or("")
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim();
                first.rsplit_once(' ').map_or_else(
                    || first.to_lowercase(),
                    |(given, last)| format!("{last}, {given}").to_lowercase(),
                )
            }
            WorkSort::Series => {
                let series =
                    first.and_then(|meta| Some((meta.series.clone()?, meta.series_index.clone())));
                crate::store::library_index::series_sort_key(series.as_ref())
            }
            WorkSort::Length => {
                let duration = entry
                    .editions
                    .iter()
                    .filter_map(|held| held.edition.metadata.length_minutes)
                    .max()
                    .unwrap_or_default()
                    .max(0);
                format!("{:019}", i64::MAX - duration)
            }
        };
        Self(value, title, entry.key.clone())
    }
}

impl WindowSnapshot {
    /// Indexes the merged entries of a single linked-inventory revision.
    #[must_use]
    pub fn from_entries(revision: i64, entries: Vec<WindowEntry>) -> Self {
        Self {
            revision,
            origins: BTreeMap::new(),
            entries: entries
                .into_iter()
                .map(|entry| (entry.key.clone(), entry))
                .collect(),
            orders: Default::default(),
        }
    }

    /// Returns the merged entries by stable identity.
    ///
    /// ```compile_fail
    /// use bookclerk_library::store_support::window_snapshot::WindowSnapshot;
    /// let mut snapshot = WindowSnapshot::from_entries(0, Vec::new());
    /// snapshot.entries.clear();
    /// ```
    #[must_use]
    pub fn entries(&self) -> &BTreeMap<String, WindowEntry> {
        &self.entries
    }

    /// Yields the exact, nonempty work ids in a comma-separated attachment selection.
    pub fn attachment_ids(work_ids: &str) -> impl Iterator<Item = &str> {
        work_ids.split(',').filter(|id| !id.is_empty())
    }

    /// Returns only the merged editions attached to the selected visible local works.
    ///
    /// # Errors
    ///
    /// Returns an invalid-input error for selections over 200 ids.
    pub fn attachments(&self, work_ids: &str) -> Result<Vec<WindowEntry>> {
        let ids: BTreeSet<_> = Self::attachment_ids(work_ids).collect();
        if ids.len() > 200 {
            return Err(LibraryError::Invalid(
                "at most 200 work ids may be requested".into(),
            ));
        }
        Ok(ids
            .into_iter()
            .filter_map(|id| self.entries.get(&format!("work:{id}")).cloned())
            .collect())
    }

    /// Returns one keyset page of matching entries in the requested Library
    /// order. The cursor includes sort values so removing its work between
    /// pages does not invalidate it.
    ///
    /// # Errors
    ///
    /// Returns an invalid-input error for a malformed cursor or one issued under another sort.
    pub fn page(
        &self,
        sort: crate::WorkSort,
        after: Option<&str>,
        limit: usize,
        matches: impl Fn(&WindowEntry) -> bool,
    ) -> Result<(Vec<WindowEntry>, Option<String>)> {
        use crate::WorkSort;
        let slot = match sort {
            WorkSort::Title => 0,
            WorkSort::Author => 1,
            WorkSort::Added => 2,
            WorkSort::Series => 3,
            WorkSort::Purchased => 4,
            WorkSort::Length => 5,
        };
        let keys = self.orders[slot].get_or_init(|| {
            let mut keys: Vec<_> = self
                .entries
                .values()
                .map(|entry| WindowOrderKey::of(entry, sort))
                .collect();
            keys.sort_unstable();
            keys
        });
        let mut start = 0;
        if let Some(token) = after {
            let (previous, key): (WorkSort, WindowOrderKey) = serde_json::from_str(token)
                .map_err(|_| LibraryError::Invalid("invalid linked works cursor".into()))?;
            if previous != sort {
                return Err(LibraryError::Invalid("linked works sort changed".into()));
            }
            start = keys.partition_point(|k| k <= &key);
        }
        let limit = limit.clamp(1, 200);
        let mut entries = Vec::new();
        let mut last = None;
        for key in &keys[start..] {
            let Some(entry) = self.entries.get(&key.2).filter(|entry| matches(entry)) else {
                continue;
            };
            if entries.len() == limit {
                let token = serde_json::to_string(&(sort, last))
                    .map_err(|err| LibraryError::Other(err.into()))?;
                return Ok((entries, Some(token)));
            }
            last = Some(key);
            entries.push(entry.clone());
        }
        Ok((entries, None))
    }
}

/// One edition of a [`WindowEntry`], and the library that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowEntryEdition {
    /// The library (parent library id) that holds it for the person.
    pub parent_library_id: String,
    /// The library's origin, for display.
    pub owner_origin: String,
    /// The edition as that library sent it.
    pub edition: LookupEdition,
    /// Whether the person holds it there through a store account of their
    /// own.
    pub yours: bool,
    /// The copy of its audio that library holds, when it stated one.
    pub copy: Option<WindowCopy>,
    /// That library's own key for the edition's work (its work id, or
    /// `edition-<id>` for an edition with no work there): what to ask the
    /// library for when only one of its branches lists the edition.
    pub work_ref: String,
}

/// One work in the window's merged view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowEntry {
    /// A key for the entry that stays the same while its rows do: the
    /// local work id when it has one, else its first edition's library,
    /// store, marketplace and product id.
    pub key: String,
    /// The work of this install's library the entry was placed on, if any.
    pub work_id: Option<String>,
    /// Every edition held for the person, over every library, in library
    /// then store order.
    pub editions: Vec<WindowEntryEdition>,
}

impl WindowEntry {
    /// The entry's title: its first edition's.
    #[must_use]
    pub fn title(&self) -> &str {
        self.editions
            .first()
            .map_or("", |e| e.edition.metadata.title.as_str())
    }

    /// The formats any library has, deduplicated.
    #[must_use]
    pub fn formats(&self) -> Vec<LookupFormat> {
        let mut formats: Vec<LookupFormat> = self
            .editions
            .iter()
            .flat_map(|e| e.edition.formats.iter().copied())
            .collect();
        formats.sort();
        formats.dedup();
        formats
    }
}
