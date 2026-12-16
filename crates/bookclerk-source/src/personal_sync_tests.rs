//! The sync engine against an in-memory library and a scripted store.
// Test code: a failed setup step is the test failing.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::unimplemented)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bookclerk_library::{FieldEdit, LibraryStore, Review, SourceScope, UserRole, UserStateEdit};
use bookclerk_plugin_abi::{
    FinishedState, PersonalFields, PersonalStateChange, PersonalStateEntry, PersonalWriteOutcome,
    PersonalWriteStatus, ReadPersonalStateResult,
};

use super::sync_personal_state;
use crate::traits::{ContentSource, PortalAuthMode};
use crate::{
    PersonalStateQuery, PersonalStateSupport, Result, SourceAccount, SourceBrand, SourceError,
};

const BRAND: SourceBrand = SourceBrand {
    id: "audible",
    name: "Audible",
    bg: "#000000",
    fg: "#ffffff",
    accent: "#111111",
    icon_url: "https://example.invalid/icon",
};

const ALL: PersonalFields = PersonalFields {
    position: true,
    finished: true,
    ratings: true,
    review: true,
};

/// What the scripted store holds and saw.
#[derive(Default)]
struct StoreState {
    /// Entries the store answers, by product id.
    entries: Vec<PersonalStateEntry>,
    /// Entries per page; 0 answers everything on one page.
    page_size: usize,
    /// The status every write gets.
    status: Option<PersonalWriteStatus>,
    /// Fail reads with this many rate limits first.
    fail_reads: bool,
    /// Every read query.
    reads: Vec<PersonalStateQuery>,
    /// Every write batch.
    writes: Vec<Vec<PersonalStateChange>>,
}

/// A storefront that keeps personal state in memory.
struct Scripted {
    support: PersonalStateSupport,
    state: Arc<Mutex<StoreState>>,
}

#[async_trait]
impl ContentSource for Scripted {
    fn id(&self) -> &str {
        "audible"
    }

    fn plugin_key(&self) -> &str {
        "audible"
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        None
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::Password
    }

    fn portal_brand(&self) -> SourceBrand {
        BRAND
    }

    fn personal_state_support(&self) -> PersonalStateSupport {
        self.support.clone()
    }

    async fn read_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        query: &PersonalStateQuery,
    ) -> Result<Option<ReadPersonalStateResult>> {
        let mut state = self.state.lock().unwrap();
        state.reads.push(query.clone());
        if state.fail_reads {
            return Err(SourceError::Other(anyhow::anyhow!("store unavailable")));
        }
        let asked: Vec<PersonalStateEntry> = state
            .entries
            .iter()
            .filter(|e| query.product_ids.contains(&e.product_id))
            .cloned()
            .collect();
        let start: usize = query.cursor.parse().unwrap_or(0);
        let size = if state.page_size == 0 {
            asked.len().max(1)
        } else {
            state.page_size
        };
        let end = (start + size).min(asked.len());
        let next_cursor = if end < asked.len() {
            end.to_string()
        } else {
            String::new()
        };
        Ok(Some(ReadPersonalStateResult {
            entries: asked.get(start..end).unwrap_or_default().to_vec(),
            sync_token: if next_cursor.is_empty() {
                "tok-1".into()
            } else {
                String::new()
            },
            next_cursor,
            refreshed_credentials: None,
        }))
    }

    async fn write_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        changes: &[PersonalStateChange],
    ) -> Result<Vec<PersonalWriteOutcome>> {
        let mut state = self.state.lock().unwrap();
        state.writes.push(changes.to_vec());
        let status = state.status.unwrap_or(PersonalWriteStatus::Applied);
        Ok(changes
            .iter()
            .map(|change| PersonalWriteOutcome {
                product_id: change.entry.product_id.clone(),
                status,
                code: None,
                message: None,
            })
            .collect())
    }

    async fn login(
        &self,
        _scope: &SourceScope,
        _opts: crate::LoginOptions,
    ) -> Result<SourceAccount> {
        unimplemented!("personal-state stub")
    }

    async fn list_accounts(&self, _scope: &SourceScope) -> Result<Vec<SourceAccount>> {
        Ok(vec![SourceAccount {
            account_id: "riley-acct".into(),
            source: "audible".into(),
            marketplace: "us".into(),
            label: None,
            scan_enabled: true,
        }])
    }

    async fn scan(
        &self,
        _scope: &SourceScope,
        _opts: crate::ScanOptions,
    ) -> Result<crate::ScanSummary> {
        Ok(crate::ScanSummary {
            accounts: 1,
            ..crate::ScanSummary::default()
        })
    }

    async fn fetch_title(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &crate::FetchOptions,
    ) -> Result<crate::SourceFetch> {
        unimplemented!("personal-state stub")
    }
}

/// A library where Riley's account holds `asins` (ten hours each);
/// answers the store, Riley and each title's work.
async fn library(asins: &[&str]) -> (LibraryStore, i64, Vec<String>) {
    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    let store = LibraryStore::from_connection(db);
    let user = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    store
        .upsert_account("audible", "riley-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user, Some("Riley"))
        .await
        .unwrap()
        .id;
    store
        .link_account(identity, "audible", "riley-acct", "audible")
        .await
        .unwrap();
    let mut works = Vec::new();
    for asin in asins {
        let mut book =
            bookclerk_library::NewBook::minimal(*asin, "riley-acct", "us", format!("Title {asin}"));
        book.length_minutes = Some(600);
        let record = store.upsert_book(&book).await.unwrap();
        works.push(
            store
                .work_of_holding(&record.holding_id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    (store, user, works)
}

fn scripted(support: PersonalStateSupport) -> (Scripted, Arc<Mutex<StoreState>>) {
    let state = Arc::new(Mutex::new(StoreState::default()));
    (
        Scripted {
            support,
            state: Arc::clone(&state),
        },
        state,
    )
}

fn full_support() -> PersonalStateSupport {
    PersonalStateSupport {
        reads: ALL,
        writes: ALL,
    }
}

fn store_entry(asin: &str) -> PersonalStateEntry {
    PersonalStateEntry {
        product_id: asin.into(),
        position_ms: Some(1_200_000),
        position_changed_at_unix_ms: Some(1_000),
        runtime_ms: Some(36_000_000),
        finished: FinishedState::Finished,
        finished_changed_at_unix_ms: Some(1_000),
        rating_overall: Some(4),
        ratings_changed_at_unix_ms: Some(1_000),
        review_title: Some("Fine".into()),
        review_text: Some("A fine listen.".into()),
        review_changed_at_unix_ms: Some(1_000),
        ..PersonalStateEntry::default()
    }
}

fn scope(library: &LibraryStore, source: &Scripted) -> SourceScope {
    crate::traits::source_scope(library, source)
}

#[tokio::test]
async fn a_first_sync_pulls_the_stores_state_then_pushes_a_later_edit() {
    let (library, user, works) = library(&["B0PS000001"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().entries = vec![store_entry("B0PS000001")];
    let scope = scope(&library, &source);

    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.titles, 1);
    assert_eq!(summary.pulled, 1);
    assert_eq!(summary.pushed, 0);
    let review = library.user_review(user, &works[0]).await.unwrap().unwrap();
    assert_eq!(review.review.text, "A fine listen.");
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status.pulled_at.is_some() && status.last_error.is_none());

    // Riley rates it five stars here; the next sync sends only that.
    library
        .edit_user_title_state(
            user,
            &works[0],
            &UserStateEdit {
                rating_overall: FieldEdit::Set(5.0),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", Some(&works[0]))
        .await
        .expect("sync");
    assert_eq!((summary.pushed, summary.applied), (1, 1));
    {
        let state = state.lock().unwrap();
        let change = &state.writes[0][0];
        assert!(change.fields.ratings && !change.fields.review);
        assert_eq!(change.entry.rating_overall, Some(5));
        assert_eq!(state.reads.last().unwrap().sync_token, "tok-1");
    }
    // Applied: nothing left to send.
    state.lock().unwrap().entries[0].rating_overall = Some(5);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pulled, summary.pushed), (0, 0));
}

#[tokio::test]
async fn refused_and_failed_writes_are_counted_and_only_refusals_settle() {
    let (library, user, works) = library(&["B0PS000002"]).await;
    let (source, state) = scripted(full_support());
    let scope = scope(&library, &source);
    library
        .write_user_review(
            user,
            &works[0],
            Some(&Review {
                title: None,
                text: "Mine.".into(),
            }),
            Some(true),
        )
        .await
        .unwrap();

    state.lock().unwrap().status = Some(PersonalWriteStatus::Failed);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pushed, summary.failed), (1, 1));

    state.lock().unwrap().status = Some(PersonalWriteStatus::Refused);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(
        (summary.pushed, summary.refused),
        (1, 1),
        "a failure is retried"
    );

    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pushed, 0, "a refusal is not resent");
    assert_eq!(state.lock().unwrap().writes.len(), 2);
}

#[tokio::test]
async fn reads_follow_the_stores_pages() {
    let asins = ["B0PS000003", "B0PS000004", "B0PS000005"];
    let (library, _user, _works) = library(&asins).await;
    let (source, state) = scripted(PersonalStateSupport {
        reads: ALL,
        writes: PersonalFields::default(),
    });
    {
        let mut state = state.lock().unwrap();
        state.entries = asins.iter().map(|a| store_entry(a)).collect();
        state.page_size = 1;
    }
    let scope = scope(&library, &source);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pulled, 3);
    let state = state.lock().unwrap();
    assert_eq!(state.reads.len(), 3);
    assert_eq!(state.reads[1].cursor, "1");
    assert!(state.writes.is_empty());
}

#[tokio::test]
async fn a_failed_read_is_recorded_on_the_account() {
    let (library, _user, _works) = library(&["B0PS000006"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().fail_reads = true;
    let scope = scope(&library, &source);
    let err = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect_err("the read fails");
    assert!(err.to_string().contains("store unavailable"), "{err}");
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status
        .last_error
        .as_deref()
        .is_some_and(|e| e.contains("store unavailable")));
}

#[tokio::test]
async fn nothing_runs_without_support_a_switch_or_a_patron() {
    let (library, _user, _works) = library(&["B0PS000007"]).await;
    let (bare, _) = scripted(PersonalStateSupport::default());
    let scope = scope(&library, &bare);
    let summary = sync_personal_state(&library, &bare, &scope, "riley-acct", None)
        .await
        .unwrap();
    assert_eq!(summary.skipped, Some("store syncs no personal state"));

    let (source, state) = scripted(full_support());
    library
        .set_personal_sync_enabled("audible", "riley-acct", false)
        .await
        .unwrap();
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .unwrap();
    assert_eq!(summary.skipped, Some("sync is off for the account"));

    library
        .upsert_account("audible", "nobody", "us", None, true, "audible")
        .await
        .unwrap();
    let summary = sync_personal_state(&library, &source, &scope, "nobody", None)
        .await
        .unwrap();
    assert_eq!(summary.skipped, Some("no patron is linked to the account"));
    assert!(state.lock().unwrap().reads.is_empty());
}

#[tokio::test]
async fn a_scan_syncs_the_accounts_it_read() {
    let (library, user, works) = library(&["B0PS000008"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().entries = vec![store_entry("B0PS000008")];
    let mut registry = crate::SourceRegistry::new();
    registry.register(Arc::new(source));
    registry
        .scan_all(&library, crate::ScanOptions::default())
        .await
        .expect("scan");
    assert!(library
        .user_review(user, &works[0])
        .await
        .unwrap()
        .is_some());
    let named = crate::ScanOptions {
        accounts: vec!["riley-acct".into()],
        ..crate::ScanOptions::default()
    };
    registry.scan_all(&library, named).await.expect("scan");
    assert_eq!(state.lock().unwrap().reads.len(), 2);
}

#[test]
fn a_pulled_field_left_unwritten_keeps_its_old_baseline() {
    use bookclerk_library::{
        Agreed, PersonalBaseline, PersonalPull, PulledFields, Ratings, TitlePlan,
    };
    let old = PersonalBaseline {
        position: Some(Agreed { value: Some(100) }),
        ..PersonalBaseline::default()
    };
    let pulled = PersonalBaseline {
        position: Some(Agreed { value: Some(200) }),
        ratings: Some(Agreed {
            value: Some(Ratings {
                overall: Some(4),
                performance: None,
                story: None,
            }),
        }),
        ..PersonalBaseline::default()
    };
    let mut plan = TitlePlan {
        pull: PersonalPull {
            position: Some(200),
            ratings: Some(pulled.ratings.clone().and_then(|a| a.value)),
            ..PersonalPull::default()
        },
        push: None,
        baseline: pulled.clone(),
        pushed: pulled.clone(),
    };
    let written = PulledFields {
        ratings: true,
        ..PulledFields::default()
    };
    super::keep_unwritten(&mut plan, Some(&old), written);
    assert_eq!(
        plan.baseline.position, old.position,
        "the position merges again"
    );
    assert_eq!(plan.pushed.position, old.position);
    assert_eq!(
        plan.baseline.ratings, pulled.ratings,
        "the written field stays"
    );
}
