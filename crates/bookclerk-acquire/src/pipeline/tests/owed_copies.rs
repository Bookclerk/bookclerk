//! Copies that fail, wait and are written again one by one: an acquire
//! keeps what it can store, and the next one writes only what is owed.

use super::*;
use crate::library_copies::StoredFrom;
use crate::record::{AcquireRun, CopyLanguage};

/// The extra output copy of these tests.
const EXTRA: &str = "mp3:64k";

/// A copy as recorded: its destination, name, state and key.
type Row = (String, String, CopyState, Option<String>);

/// The recorded copies of `edition`, in order.
async fn rows(store: &LibraryStore, edition: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = store
        .copies_of_editions(&[edition.to_owned()])
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.destination,
                row.label.to_string(),
                row.state,
                row.storage_key,
            )
        })
        .collect();
    rows.sort();
    rows
}

/// An audible library of one title whose main output is the store's file
/// and whose extra copy is [`EXTRA`].
struct Shelf {
    /// The library.
    store: LibraryStore,
    /// The title's edition.
    edition: String,
    /// The title's holding.
    holding: String,
    /// Holds the scratch and destination folders.
    tmp: tempfile::TempDir,
    /// The folder of the main output on a destination.
    main_dir: String,
    /// The job every acquire runs as.
    job: String,
    /// The store's fetches.
    fetches: Arc<std::sync::atomic::AtomicUsize>,
}

impl Shelf {
    /// A library with `product` on it, nothing acquired.
    async fn new(product: &str) -> Self {
        media_in_process();
        let store = test_store().await;
        let holding = edition_book(&store, product, "user-1", "Twin", None).await;
        let edition = store.edition_of_holding(&holding).await.unwrap().unwrap();
        let id = short_id(&store, &holding).await;
        let tmp = tempfile::tempdir().unwrap();
        let job = job_id(&store).await;
        std::fs::create_dir_all(tmp.path().join("cache")).unwrap();
        Self {
            store,
            edition,
            holding,
            tmp,
            job,
            main_dir: format!("Twin [{id}]"),
            fetches: Arc::default(),
        }
    }

    /// The folder `path` under the destination `local`.
    fn local(&self, path: &str) -> PathBuf {
        self.tmp.path().join("local").join(path)
    }

    /// The key of the main output, the store's one part as delivered.
    fn main_key(&self) -> String {
        format!("{}/Twin — Part 1.m4b", self.main_dir)
    }

    /// The destination `local`, receiving the main output and [`EXTRA`].
    fn destinations(&self) -> AcquireDestinations {
        let mut destinations = title_named_destinations(&self.local(""), Arc::default());
        destinations.items[0].options.copies = vec![output_copy(EXTRA)];
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        destinations
    }

    /// Acquires `product` to `destinations`.
    async fn acquire(
        &self,
        product: &str,
        destinations: &AcquireDestinations,
    ) -> Result<AcquireResult> {
        let source = RealAudioSource {
            fetches: self.fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let cache = self.tmp.path().join("cache");
        let req = edition_req(&cache, self.job.clone(), product, "user-1");
        acquire_book(&self.store, destinations, req, &source).await
    }

    /// The key the title is recorded as acquired at.
    async fn title_key(&self) -> Option<String> {
        let title = self
            .store
            .acquire_title_of_holding(&self.holding)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(title.status, AcquireStatus::Acquired);
        title.storage_key
    }
}

/// The main output's writes all fail: the copy after it is still stored,
/// the title is acquired at it, and only the main output waits. The next
/// acquire writes the main output alone and names the title by it.
#[tokio::test]
async fn a_first_copy_that_fails_everywhere_leaves_the_others_stored() {
    let shelf = Shelf::new("B00FIRST").await;
    let destinations = shelf.destinations();
    // A folder where the main output's file would be.
    let main_key = shelf.main_key();
    let blocked = shelf.local(&main_key);
    std::fs::create_dir_all(blocked.join("in the way")).unwrap();

    let first = shelf.acquire("B00FIRST", &destinations).await.unwrap();
    let extra_key = format!("mp3 64k/{}/Twin.mp3", shelf.main_dir);
    assert_eq!(first.storage_key, extra_key);
    assert_eq!(shelf.title_key().await.as_deref(), Some(&*extra_key));
    assert_eq!(
        rows(&shelf.store, &shelf.edition).await,
        [
            (
                "local".to_owned(),
                "mp3:64k".to_owned(),
                CopyState::Stored,
                Some(extra_key.clone())
            ),
            (
                "local".to_owned(),
                "original:original".to_owned(),
                CopyState::Pending,
                None
            ),
        ]
    );

    std::fs::remove_dir_all(&blocked).unwrap();
    // Changed to show whether the next acquire writes it.
    std::fs::write(shelf.local(&extra_key), b"kept").unwrap();
    let again = shelf.acquire("B00FIRST", &destinations).await.unwrap();
    assert_eq!(std::fs::read(shelf.local(&extra_key)).unwrap(), b"kept");
    assert!(shelf.local(&main_key).is_file());
    assert_eq!(again.storage_key, main_key);
    assert_eq!(shelf.title_key().await.as_deref(), Some(&*main_key));
    assert_eq!(
        shelf.fetches.load(Ordering::SeqCst),
        2,
        "no stored copy is the main output's, so the store is asked"
    );
    assert!(rows(&shelf.store, &shelf.edition)
        .await
        .iter()
        .all(|(_, _, state, _)| *state == CopyState::Stored));
}

/// With no copy stored, the acquire fails with the first copy's failure.
#[tokio::test]
async fn an_acquire_with_no_copy_stored_fails() {
    let shelf = Shelf::new("B00NONE").await;
    let destinations = shelf.destinations();
    std::fs::create_dir_all(shelf.local(&shelf.main_key()).join("in the way")).unwrap();
    std::fs::write(shelf.local("mp3 64k"), b"in the way").unwrap();
    assert!(shelf.acquire("B00NONE", &destinations).await.is_err());
    assert!(rows(&shelf.store, &shelf.edition).await.is_empty());
}

/// An extra copy that fails on a destination that holds the main output is
/// written again alone, from the stored main output: nothing is
/// downloaded, and the main output is not touched.
#[tokio::test]
async fn an_extra_copy_that_fails_beside_the_main_one_is_retried_alone() {
    let shelf = Shelf::new("B00EXTRA").await;
    let destinations = shelf.destinations();
    let blocked = shelf.local("mp3 64k");
    std::fs::write(&blocked, b"in the way").unwrap();

    let first = shelf.acquire("B00EXTRA", &destinations).await.unwrap();
    let main_key = shelf.main_key();
    assert_eq!(first.storage_key, main_key);
    let stored = |label: &str, key: &str| {
        (
            "local".to_owned(),
            label.to_owned(),
            CopyState::Stored,
            Some(key.to_owned()),
        )
    };
    let main = stored("original:original", &main_key);
    assert_eq!(
        rows(&shelf.store, &shelf.edition).await,
        [
            (
                "local".to_owned(),
                "mp3:64k".to_owned(),
                CopyState::Pending,
                None
            ),
            main.clone(),
        ]
    );
    let written_at = |key: &str| {
        std::fs::metadata(shelf.local(key))
            .unwrap()
            .modified()
            .unwrap()
    };
    let before = written_at(&main_key);

    // A second failure counts on the extra copy only.
    let again = shelf.acquire("B00EXTRA", &destinations).await.unwrap();
    assert_eq!(again.storage_key, main_key);
    let attempts: Vec<(String, u32)> = shelf
        .store
        .copies_of_editions(std::slice::from_ref(&shelf.edition))
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.label.to_string(), row.attempts))
        .collect();
    assert!(
        attempts.contains(&("mp3:64k".to_owned(), 2)),
        "{attempts:?}"
    );
    assert!(
        attempts.contains(&("original:original".to_owned(), 0)),
        "{attempts:?}"
    );

    std::fs::remove_file(&blocked).unwrap();
    let filled = shelf.acquire("B00EXTRA", &destinations).await.unwrap();
    assert_eq!(filled.storage_key, main_key);
    assert_eq!(shelf.title_key().await.as_deref(), Some(&*main_key));
    let extra_key = format!("mp3 64k/{}/Twin.mp3", shelf.main_dir);
    assert_eq!(
        rows(&shelf.store, &shelf.edition).await,
        [stored("mp3:64k", &extra_key), main]
    );
    assert_eq!(
        written_at(&main_key),
        before,
        "the main output is not written"
    );
    assert_eq!(
        shelf.fetches.load(Ordering::SeqCst),
        1,
        "the copy is made from the stored one"
    );
}

/// Names English as the language of every recorded stream, so a copy made
/// per language is known to be whole and may be made from a stored one.
async fn name_the_language(shelf: &Shelf) {
    use sea_orm::ConnectionTrait as _;
    shelf
        .store
        .db()
        .execute_unprepared("UPDATE edition_file_streams SET language = 'en'")
        .await
        .unwrap();
}

/// A copy in one file per chapter that waits is written again, although a
/// chapter's file is there: that one does not say the others are.
#[tokio::test]
async fn a_waiting_copy_in_chapters_is_not_settled_by_one_file() {
    let shelf = Shelf::new("B00PARTS").await;
    let mut destinations = shelf.destinations();
    let split = output_copy("mp3_chapters:64k");
    destinations.items[0].options.copies = vec![split.clone()];
    shelf.acquire("B00PARTS", &destinations).await.unwrap();
    name_the_language(&shelf).await;
    let there = shelf
        .store
        .edition_audio_files(&shelf.edition)
        .await
        .unwrap()
        .into_iter()
        .find(|file| file.copy.as_ref() == Some(&split))
        .expect("a chapter's file");
    assert!(shelf.local(&there.storage_key).exists());
    shelf
        .store
        .set_copy_pending(
            &shelf.edition,
            "local",
            &CopyLabel::new(Some(split.clone()), None),
            "stopped after a chapter",
            chrono::Utc::now(),
        )
        .await
        .unwrap();

    let again = shelf.acquire("B00PARTS", &destinations).await.unwrap();
    assert!(
        again.written_keys.contains(&there.storage_key),
        "{:?}",
        again.written_keys
    );
    let after = rows(&shelf.store, &shelf.edition).await;
    assert!(after.iter().all(|row| row.2 == CopyState::Stored));
    assert_eq!(shelf.fetches.load(Ordering::SeqCst), 1);
}

/// A fill does not take one chapter's file for the whole copy either, on a
/// destination where every copy failed for good.
#[tokio::test]
async fn a_fill_makes_a_failed_copy_in_chapters_whole() {
    let shelf = Shelf::new("B00FILL").await;
    let mut destinations = shelf.destinations();
    let split = output_copy("mp3_chapters:64k");
    let mut second = title_named_destinations(&shelf.tmp.path().join("second"), Arc::default())
        .items
        .remove(0);
    second.id = DestinationId::new("second").unwrap();
    destinations.items.push(second);
    for item in &mut destinations.items {
        item.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        item.options.copies = vec![split.clone()];
    }
    shelf.acquire("B00FILL", &destinations).await.unwrap();
    name_the_language(&shelf).await;
    for row in stored_rows(&shelf).await {
        if row.destination == "second" {
            for _ in 0..bookclerk_library::MAX_COPY_ATTEMPTS {
                shelf
                    .store
                    .set_copy_pending(
                        &shelf.edition,
                        "second",
                        &row.label,
                        "stopped after a chapter",
                        chrono::Utc::now(),
                    )
                    .await
                    .unwrap();
            }
        }
    }
    let there = shelf
        .store
        .edition_audio_files(&shelf.edition)
        .await
        .unwrap()
        .into_iter()
        .find(|file| file.destination == "second" && file.copy.as_ref() == Some(&split))
        .expect("a chapter's file");

    destinations.store = StoreAccess::NotThisRun;
    let cache = shelf.tmp.path().join("cache");
    let mut req = edition_req(&cache, shelf.job.clone(), "B00FILL", "user-1");
    req.filling = Some(Filling::Failed);
    let source = RealAudioSource {
        fetches: shelf.fetches.clone(),
        companion_pdf: None,
        mp3: false,
        chapters: Vec::new(),
    };
    let filled = acquire_book(&shelf.store, &destinations, req, &source)
        .await
        .unwrap();
    assert!(
        filled.written_keys.contains(&there.storage_key),
        "{:?}",
        filled.written_keys
    );
    let after = rows(&shelf.store, &shelf.edition).await;
    assert_eq!(after.len(), 4);
    assert!(after.iter().all(|row| row.2 == CopyState::Stored));
    assert_eq!(shelf.fetches.load(Ordering::SeqCst), 1);
}

/// A waiting copy the library no longer makes is forgotten by the next
/// acquire that writes something, so it is not retried for good; a stored
/// one stays recorded.
#[tokio::test]
async fn a_waiting_copy_no_longer_made_is_forgotten() {
    let shelf = Shelf::new("B00GONE").await;
    let destinations = shelf.destinations();
    shelf.acquire("B00GONE", &destinations).await.unwrap();
    let label = |copy: &str| CopyLabel::new(Some(output_copy(copy)), None);
    let now = chrono::Utc::now();
    for waiting in [label("opus:64k"), CopyLabel::default()] {
        shelf
            .store
            .set_copy_pending(&shelf.edition, "local", &waiting, "offline", now)
            .await
            .unwrap();
    }
    shelf
        .store
        .set_copy_stored(&shelf.edition, "local", &label("mp3:96k"), "older/Twin.mp3")
        .await
        .unwrap();
    shelf.acquire("B00GONE", &destinations).await.unwrap();
    let names: Vec<String> = rows(&shelf.store, &shelf.edition)
        .await
        .into_iter()
        .map(|(_, name, ..)| name)
        .collect();
    assert_eq!(names, ["mp3:64k", "mp3:96k", "original:original"]);
    assert_eq!(shelf.fetches.load(Ordering::SeqCst), 1);
}

/// A copy made once per language keeps the languages it stored when one
/// fails, and only that one is written again.
#[tokio::test]
async fn a_language_that_fails_is_retried_alone() {
    let shelf = Shelf::new("B00LANGS").await;
    let mut destinations = title_named_destinations(&shelf.local(""), Arc::default());
    destinations.items[0].options.format = bookclerk_config::OutputFormat::SingleMp3;
    let owner = shelf
        .store
        .file_owner_of_holding(&shelf.holding)
        .await
        .unwrap()
        .unwrap();
    let mut copies = recorded_targets(
        &shelf.store,
        &destinations,
        &owner,
        &StoredFrom::default(),
        &AcquireRun::new(),
    );
    let cache = shelf.tmp.path().join("cache");
    let mut req = edition_req(&cache, shelf.job.clone(), "B00LANGS", "user-1");
    req.options = destinations.primary_destination().options.clone();
    pin_call_number(&mut req, Some(&owner));
    let work_dir = cache.join("acquire").join(&shelf.holding);
    let fetch = || {
        std::fs::create_dir_all(&work_dir).unwrap();
        let m4b = work_dir.join("store.m4b");
        two_language_m4b(&m4b);
        PlainFetch {
            parts: Vec::new(),
            m4b_path: Some(m4b),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        }
    };
    let english = shelf.local(&format!("{}/Twin (en).mp3", shelf.main_dir));
    let spanish = shelf.local(&format!("{}/Twin (es).mp3", shelf.main_dir));
    // A folder where the English file would be: the first language fails.
    std::fs::create_dir_all(english.join("in the way")).unwrap();
    let summary = |result: &AcquireResult| -> Vec<(Option<String>, bool)> {
        let mut outcomes: Vec<(Option<String>, bool)> = result
            .copies
            .iter()
            .map(|copy| {
                (
                    copy.language.clone(),
                    matches!(copy.result, CopyResult::Stored { .. }),
                )
            })
            .collect();
        outcomes.sort();
        outcomes
    };
    let result = store_copies(
        &shelf.store,
        &copies,
        &req,
        &work_dir,
        fetch(),
        None,
        AudioFrom::Store,
    )
    .await
    .unwrap();
    assert_eq!(
        summary(&result),
        [(Some("en".into()), false), (Some("es".into()), true)]
    );
    assert!(result.storage_key.ends_with("Twin (es).mp3"));

    std::fs::remove_dir_all(&english).unwrap();
    std::fs::write(&spanish, b"kept").unwrap();
    copies[0].only = Some(vec![CopyWrite {
        destination: destinations.primary.clone(),
        owed: vec![CopyLabel::new(Some(copies[0].copy.clone()), Some("en"))],
        settled: vec!["es".into()],
    }]);
    let result = store_copies(
        &shelf.store,
        &copies,
        &req,
        &work_dir,
        fetch(),
        None,
        AudioFrom::Store,
    )
    .await
    .unwrap();
    assert_eq!(summary(&result), [(Some("en".into()), true)]);
    assert!(english.is_file());
    assert_eq!(std::fs::read(&spanish).unwrap(), b"kept");

    // The store's delivery no longer has the language that waits: nothing
    // is written, and nothing failed.
    std::fs::write(&english, b"kept").unwrap();
    let french = CopyLabel::new(Some(copies[0].copy.clone()), Some("fr"));
    copies[0].only = Some(vec![CopyWrite {
        destination: destinations.primary.clone(),
        owed: vec![french.clone()],
        settled: vec!["en".into(), "es".into()],
    }]);
    let result = store_copies(
        &shelf.store,
        &copies,
        &req,
        &work_dir,
        fetch(),
        None,
        AudioFrom::Store,
    )
    .await
    .unwrap();
    assert!(result.storage_key.is_empty());
    assert!(result.copies.is_empty(), "{result:?}");
    // Nor is a delivery in one language written beside the languages kept.
    let mut single = fetch();
    let one = work_dir.join("one.m4b");
    real_m4b(&one);
    single.m4b_path = Some(one);
    let result = store_copies(
        &shelf.store,
        &copies,
        &req,
        &work_dir,
        single,
        None,
        AudioFrom::Store,
    )
    .await
    .unwrap();
    assert!(result.copies.is_empty(), "{result:?}");

    // One whose streams cannot be read fails the language that waits.
    let mut unread = fetch();
    let broken = work_dir.join("broken.m4b");
    std::fs::write(&broken, b"not audio").unwrap();
    unread.m4b_path = Some(broken);
    assert!(store_copies(
        &shelf.store,
        &copies,
        &req,
        &work_dir,
        unread,
        None,
        AudioFrom::Store
    )
    .await
    .is_err());
    for file in [&english, &spanish] {
        assert_eq!(std::fs::read(file).unwrap(), b"kept");
    }
    assert!(!shelf
        .local(&format!("{}/Twin.mp3", shelf.main_dir))
        .exists());

    let mut written = vec![destinations.primary.clone()];
    let failed = copies[0].leave_out_languages(&mut written, Some("unreadable"));
    assert!(written.is_empty());
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].label(), french);
}

/// A waiting safety-net copy the store's delivery turns out not to need is
/// forgotten, and the title keeps the copy it has.
#[tokio::test]
async fn a_safety_net_copy_the_delivery_does_not_need_is_forgotten() {
    let shelf = Shelf::new("B00SAFE").await;
    let mut destinations = shelf.destinations();
    destinations.items[0].options.format = bookclerk_config::OutputFormat::EnrichedM4b;
    let first = shelf.acquire("B00SAFE", &destinations).await.unwrap();
    let waiting = CopyLabel::new(Some(original_copy()), None);
    shelf
        .store
        .set_copy_pending(
            &shelf.edition,
            "local",
            &waiting,
            "offline",
            chrono::Utc::now(),
        )
        .await
        .unwrap();
    let before = rows(&shelf.store, &shelf.edition).await;
    assert_eq!(before.len(), 3);
    let again = shelf.acquire("B00SAFE", &destinations).await.unwrap();
    assert_eq!(again.storage_key, first.storage_key);
    assert_eq!(
        shelf.fetches.load(Ordering::SeqCst),
        2,
        "the store is asked"
    );
    let after = rows(&shelf.store, &shelf.edition).await;
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(|row| row.2 == CopyState::Stored));
}

/// A copy synced to a destination is refused where another copy of the
/// edition holds the key it would take, as an acquire's own write is.
#[tokio::test]
async fn a_sync_does_not_write_over_another_copys_file() {
    let shelf = Shelf::new("B00GUARD").await;
    let mut destinations = shelf.destinations();
    let mut second = title_named_destinations(&shelf.tmp.path().join("second"), Arc::default())
        .items
        .remove(0);
    second.id = DestinationId::new("second").unwrap();
    destinations.items.push(second);
    let owner = shelf
        .store
        .file_owner_of_holding(&shelf.holding)
        .await
        .unwrap()
        .unwrap();
    let key = "Twin/Twin.m4b";
    for (dest, bytes) in destinations.items.iter().zip([&b"main"[..], b"extra"]) {
        dest.backend
            .put(
                key,
                bytes::Bytes::copy_from_slice(bytes),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
    }
    shelf
        .store
        .record_edition_copy_file(
            "second",
            key,
            &owner,
            bookclerk_library::FileRole::Audio,
            Some(&output_copy(EXTRA)),
        )
        .await
        .unwrap();
    let copies = recorded_targets(
        &shelf.store,
        &destinations,
        &owner,
        &StoredFrom::default(),
        &AcquireRun::guarding(
            destinations
                .copy_plan()
                .into_iter()
                .map(|(copy, _)| copy)
                .collect(),
        ),
    );
    let synced = sync_missing_destinations(
        &destinations,
        &copies,
        &held_main(&destinations, "local", key),
        &[(DestinationId::new("second").unwrap(), key.to_string())],
        &shelf.tmp.path().join("journal"),
    )
    .await
    .unwrap();
    assert!(
        matches!(synced[0].result, CopyResult::Failed { .. }),
        "{synced:?}"
    );
    assert_eq!(
        std::fs::read(shelf.tmp.path().join("second").join(key)).unwrap(),
        b"extra"
    );
    let files = shelf
        .store
        .edition_audio_files(&shelf.edition)
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].copy, Some(output_copy(EXTRA)));
}

/// A safety-net copy, or a copy made once per language, that waits is owed
/// by the store's delivery alone; one that is settled, or that this acquire
/// does not write, owes nothing.
#[tokio::test]
async fn only_a_waiting_copy_of_the_whole_delivery_asks_the_store() {
    let shelf = Shelf::new("B00OWES").await;
    let mut destinations = shelf.destinations();
    destinations.items[0].options.format = bookclerk_config::OutputFormat::EnrichedM4b;
    let copies: Vec<CopyTarget> = with_stream_safety_net(&destinations, destinations.copy_plan())
        .into_iter()
        .map(|(copy, destinations, when)| CopyTarget {
            copy,
            destinations,
            when,
            language: CopyLanguage::default(),
            only: None,
        })
        .collect();
    assert_eq!(copies.len(), 3);
    let mut req = edition_req(shelf.tmp.path(), "job".into(), "B00OWES", "user-1");
    req.options = destinations.primary_destination().options.clone();
    record_status(
        &shelf.store,
        &req,
        AcquireStatus::Acquired,
        Some("Twin.m4b"),
        None,
    )
    .await
    .unwrap();
    let label = |at: usize, language| CopyLabel::new(Some(copies[at].copy.clone()), language);
    shelf
        .store
        .set_copy_stored(&shelf.edition, "local", &label(0, None), "Twin.m4b")
        .await
        .unwrap();
    let read = || StoredCopies::read(&shelf.store, &shelf.edition, &destinations);
    let settled = read().await.unwrap();
    assert!(settled.complete());
    assert!(!settled.needs_the_store(&copies, &req, true));

    let now = chrono::Utc::now();
    let cases = [
        // (the waiting copy, whether the title has several languages,
        // whether only the store can bring it)
        // With nothing stored there, nobody knows whether the delivery
        // needs a safety-net copy.
        (label(0, None), false, true),
        (label(1, None), false, false),
        (label(1, None), true, true),
        (label(1, Some("es")), false, true),
        (label(2, None), false, true),
    ];
    for (waiting, vary, owed) in cases {
        shelf
            .store
            .set_copy_pending(&shelf.edition, "local", &waiting, "offline", now)
            .await
            .unwrap();
        let stored = read().await.unwrap();
        assert!(!stored.complete(), "{waiting}");
        assert_eq!(
            stored.needs_the_store(&copies, &req, vary),
            owed,
            "{waiting}, several languages: {vary}"
        );
        let mut elsewhere = req.clone();
        elsewhere.write_destinations = Some(vec![DestinationId::new("another").unwrap()]);
        assert!(!stored.needs_the_store(&copies, &elsewhere, vary));
        for row in stored_rows(&shelf).await {
            if row.label == waiting {
                assert!(shelf.store.forget_copy(&row).await.unwrap());
            }
        }
        shelf
            .store
            .set_copy_stored(&shelf.edition, "local", &label(0, None), "Twin.m4b")
            .await
            .unwrap();
    }
}

/// The edition's copy rows.
async fn stored_rows(shelf: &Shelf) -> Vec<bookclerk_library::EditionCopy> {
    shelf
        .store
        .copies_of_editions(std::slice::from_ref(&shelf.edition))
        .await
        .unwrap()
}

/// An acquire that stops after its first copies, as at the scratch limit,
/// keeps them and leaves the rest to be retried; one that is cancelled or
/// told to slow down answers with that instead.
#[tokio::test]
async fn an_acquire_stopped_after_a_copy_keeps_it() {
    let shelf = Shelf::new("B00STOP").await;
    let destinations = shelf.destinations();
    let copies = plain_targets(&destinations);
    let mut req = edition_req(shelf.tmp.path(), "job".into(), "B00STOP", "user-1");
    req.options = destinations.primary_destination().options.clone();
    let full = AcquireError::Other(anyhow::anyhow!("the scratch folder is full"));
    let mut progress = CopiesProgress::of(AudioFrom::Store);
    assert!(
        !progress.keeps_what_is_stored(&req, &full),
        "nothing stored"
    );

    let stored = CopyOutcome::new(
        destinations.primary.clone(),
        &CopyLabel::new(Some(copies[0].copy.clone()), None),
        CopyResult::Stored {
            key: "Twin.m4b".into(),
        },
    );
    let mut first = no_copy_stored(&req, vec![stored.clone()]);
    first.storage_key = "Twin.m4b".into();
    progress.result = Some(first);
    progress.next = 1;
    assert!(progress.keeps_what_is_stored(&req, &full));
    let throttled = AcquireError::Source(bookclerk_source::SourceError::RateLimited(
        Default::default(),
    ));
    assert!(!progress.keeps_what_is_stored(&req, &throttled));
    let mut cancelled = req.clone();
    cancelled.cancel = Some(Arc::new(std::sync::atomic::AtomicBool::new(true)));
    assert!(!progress.keeps_what_is_stored(&cancelled, &full));

    progress.fail_the_rest(&copies, &req, &full);
    let outcomes = progress.result.unwrap().copies;
    assert_eq!(outcomes[0], stored);
    assert_eq!(outcomes[1].copy, Some(output_copy(EXTRA)));
    assert!(matches!(outcomes[1].result, CopyResult::Failed { .. }));
    assert_eq!(outcomes.len(), 2);
}
