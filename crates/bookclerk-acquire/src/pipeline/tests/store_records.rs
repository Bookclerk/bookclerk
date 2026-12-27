//! A title made from a copy asks its store for the records no copy brings,
//! and for nothing else.

use super::*;
use crate::library_copies::tests::{MemoryCopy, OneCopy};
use bookclerk_library::FileRole;

/// What the store answers a fetch of its records alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Records {
    /// The records asked for.
    Sent,
    /// A "slow down".
    Throttled,
    /// A failure.
    Failed,
}

/// `store`, handing back its records without the audio.
struct RecordsStore<S> {
    /// The store behind it, which sends the audio.
    store: S,
    /// How it answers a records fetch.
    answer: Records,
    /// The records fetches it got: `(catalog record, clips)` asked for.
    asked: std::sync::Mutex<Vec<(bool, bool)>>,
}

impl<S> RecordsStore<S> {
    /// `store`, answering `answer`.
    fn new(store: S, answer: Records) -> Self {
        Self {
            store,
            answer,
            asked: std::sync::Mutex::default(),
        }
    }

    /// The records fetches it got so far.
    fn asked(&self) -> Vec<(bool, bool)> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl<S: ContentSource> ContentSource for RecordsStore<S> {
    fn id(&self) -> &str {
        self.store.id()
    }

    fn plugin_key(&self) -> &str {
        // The store of the test library's accounts.
        "audible"
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        self.store.portal_auth_mode()
    }

    fn portal_brand(&self) -> bookclerk_source::SourceBrand {
        self.store.portal_brand()
    }

    async fn login(
        &self,
        scope: &bookclerk_library::SourceScope,
        opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
        self.store.login(scope, opts).await
    }

    async fn list_accounts(
        &self,
        scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
        self.store.list_accounts(scope).await
    }

    async fn scan(
        &self,
        scope: &bookclerk_library::SourceScope,
        opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        self.store.scan(scope, opts).await
    }

    async fn fetch_title(
        &self,
        scope: &bookclerk_library::SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        self.store
            .fetch_title(scope, account_id, title_id, opts)
            .await
    }

    fn answers_store_records(&self) -> bool {
        true
    }

    async fn fetch_store_records(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        opts: &FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::StoreRecords> {
        let (record, clips) = (
            opts.download.save_metadata_json,
            opts.download.download_clips_bookmarks,
        );
        self.asked.lock().unwrap().push((record, clips));
        assert!(!opts.download.download_pdf && !opts.download.download_cover);
        match self.answer {
            Records::Sent => {}
            Records::Throttled => return Err(bookclerk_source::SourceError::RateLimited(None)),
            Records::Failed => return Err(bookclerk_source::SourceError::api("HTTP 500")),
        }
        let mut records = bookclerk_source::StoreRecords::default();
        if record {
            let path = opts.cache_dir.join("record.json");
            tokio::fs::write(&path, b"store record").await?;
            records.catalog_record = Some(path);
        }
        if clips {
            let path = opts.cache_dir.join("clips.json");
            tokio::fs::write(&path, b"store clips").await?;
            records.annotations = Some(path);
        }
        Ok(records)
    }
}

/// The contents of the one file under `root` whose name ends with `suffix`.
fn sidecar(root: &Path, suffix: &str) -> Option<String> {
    let mut found: Vec<_> = walk(root)
        .into_iter()
        .filter(|path| path.to_string_lossy().ends_with(suffix))
        .collect();
    assert!(found.len() <= 1, "{found:?}");
    found
        .pop()
        .map(|path| std::fs::read_to_string(path).unwrap())
}

/// One acquire of a new title a library holds a copy of.
struct Taken {
    /// How the acquire ended.
    result: AcquireResult,
    /// The destination's folder.
    dest: PathBuf,
    /// The library.
    store: LibraryStore,
    /// Whether the store asked to slow down.
    slowed: bool,
    /// The scratch folder.
    cache: PathBuf,
    /// Holds the folders.
    _tmp: tempfile::TempDir,
}

/// Acquires a title into one destination that keeps the store's record and
/// clips, from a library's copy with its catalog record when `with_record`.
async fn take(source: &dyn ContentSource, with_record: bool) -> Taken {
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    tokio::fs::create_dir_all(&cache).await.unwrap();
    let dest = tmp.path().join("dest");
    let mut destinations = title_named_destinations(&dest, Arc::default());
    for item in &mut destinations.items {
        item.options.save_metadata_json = true;
        item.options.download_clips_bookmarks = true;
    }
    let job = job_id(&store).await;
    let uuid = edition_book(&store, "B00REC", "user-1", "Twin", None).await;
    let mut files = vec![(
        "Twin.m4b",
        FileRole::Audio,
        bookclerk_tags::fixtures::tagged_m4b(),
    )];
    if with_record {
        files.push((
            "Twin.metadata.json",
            FileRole::Sidecar,
            b"copied record".to_vec(),
        ));
    }
    let copy = OneCopy::of(MemoryCopy::new(Some("audible"), files));
    let req = copy_req(&store, &cache, job, "B00REC", &uuid, copy).await;
    let slow_down = req.slow_down.clone();
    let result = acquire_book(&store, &destinations, req, source)
        .await
        .unwrap();
    let book = store
        .acquire_title_of_holding(&uuid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(book.status, AcquireStatus::Acquired);
    Taken {
        result,
        dest,
        store,
        slowed: slow_down.is_raised(),
        cache,
        _tmp: tmp,
    }
}

/// A store whose downloads are counted, and the count.
fn counted() -> (CountingSource, Arc<std::sync::atomic::AtomicUsize>) {
    let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let source = CountingSource {
        fetches: fetches.clone(),
        companion_pdf: None,
    };
    (source, fetches)
}

/// The audio comes from the library's copy, and the store is asked once,
/// for what the copy lacks, which counts against the account's pace.
#[tokio::test]
async fn a_taken_copy_gets_the_records_it_lacks_from_the_store() {
    for with_record in [false, true] {
        let (store, fetches) = counted();
        let source = RecordsStore::new(store, Records::Sent);
        let taken = take(&source, with_record).await;
        assert!(taken.result.from_library);
        assert_eq!(fetches.load(Ordering::SeqCst), 0, "no audio from the store");
        assert_eq!(source.asked(), [(!with_record, true)]);
        assert_eq!(taken.result.store_fetches, 1);
        assert_eq!(
            sidecar(&taken.dest, ".clips.json").as_deref(),
            Some("store clips")
        );
        assert_eq!(
            sidecar(&taken.dest, ".metadata.json").as_deref(),
            Some(if with_record {
                "copied record"
            } else {
                "store record"
            })
        );
        assert!(taken
            .result
            .written_keys
            .iter()
            .any(|key| key.ends_with(".clips.json")));
        assert!(walk(&taken.cache).is_empty(), "scratch is clean");
    }
}

/// A store that cannot hand back records alone is not asked: its copy lacks
/// the clips, as the title is not downloaded again only for them.
#[tokio::test]
async fn a_store_without_a_records_fetch_is_not_asked() {
    let (source, fetches) = counted();
    let taken = take(&source, true).await;
    assert!(taken.result.from_library);
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
    assert_eq!(taken.result.store_fetches, 0);
    assert_eq!(sidecar(&taken.dest, ".clips.json"), None);
}

/// Records that do not arrive cost the title nothing: it is stored without
/// them, and a store's "slow down" pauses the account.
#[tokio::test]
async fn records_that_do_not_arrive_do_not_fail_the_title() {
    for answer in [Records::Failed, Records::Throttled] {
        let (store, fetches) = counted();
        let source = RecordsStore::new(store, answer);
        let taken = take(&source, true).await;
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        assert_eq!(taken.result.store_fetches, 1, "the store was asked");
        assert_eq!(sidecar(&taken.dest, ".clips.json"), None);
        assert_eq!(taken.slowed, answer == Records::Throttled);
        let pace = taken
            .store
            .account_pace_state(source.plugin_key(), "user-1", chrono::Utc::now())
            .await
            .unwrap();
        assert_eq!(pace.cooldown_until.is_some(), answer == Records::Throttled);
    }
}

/// A destination filled from another one's stored copy gets its clips and
/// the record no stored copy has from the store, without a new download.
#[tokio::test]
async fn a_filled_destination_gets_its_records_without_a_download() {
    media_in_process();
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    tokio::fs::create_dir_all(&cache).await.unwrap();
    let (first, second) = (tmp.path().join("first"), tmp.path().join("second"));
    let mut destinations = title_named_destinations(&first, Arc::default());
    let mut other = title_named_destinations(&second, Arc::default())
        .items
        .remove(0);
    other.id = DestinationId::new("second").unwrap();
    other.options.download_clips_bookmarks = true;
    destinations.items.push(other);
    destinations.multi_destination = MultiDestinationMode::SyncMissing;
    for item in &mut destinations.items {
        item.options.download_cover = false;
    }
    let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let job = job_id(&store).await;
    // `(source, title, keeps the record)`: one file goes straight from one
    // destination to the other; with a record wanted, through the pipeline.
    // With a cover wanted that no stored copy has, the store sends the title
    // again and the clips with it, as before.
    for (at, (record, cover)) in [(false, false), (true, false), (false, true)]
        .into_iter()
        .enumerate()
    {
        destinations.items[1].options.save_metadata_json = record;
        let source = RecordsStore::new(
            RealAudioSource {
                fetches: fetches.clone(),
                companion_pdf: None,
                mp3: false,
                chapters: Vec::new(),
            },
            Records::Sent,
        );
        let product = format!("B00FILL{at}");
        edition_book(&store, &product, "user-1", "Fill", None).await;
        // The second destination is unavailable at first.
        let _ = std::fs::remove_dir_all(&second);
        std::fs::write(&second, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), &product, "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), at + 1);
        assert!(source.asked().is_empty(), "the download brought them");
        std::fs::remove_file(&second).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        destinations.items[1].options.download_cover = cover;
        let req = edition_req(&cache, job.clone(), &product, "user-1");
        let filled = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        if cover {
            assert_eq!(fetches.load(Ordering::SeqCst), at + 2);
            assert!(source.asked().is_empty(), "the download brought them");
            assert!(sidecar(&second, ".jpg").is_some(), "the cover came");
            assert!(sidecar(&second, ".clips.json").is_some());
            assert_eq!(sidecar(&second, ".metadata.json"), None);
            assert_eq!(sidecar(&first, ".clips.json"), None, "it keeps none");
            continue;
        }
        assert_eq!(fetches.load(Ordering::SeqCst), at + 1, "no new download");
        assert_eq!(source.asked(), [(record, true)]);
        assert_eq!(filled.store_fetches, 1);
        assert_eq!(
            sidecar(&second, ".clips.json").as_deref(),
            Some("store clips")
        );
        assert_eq!(
            sidecar(&second, ".metadata.json").as_deref(),
            record.then_some("store record")
        );
        assert_eq!(sidecar(&first, ".clips.json"), None, "it keeps none");
    }
}

/// A store that asks to slow down at the records is not asked for the
/// companion PDF next. One that does so at the PDF pauses the account, and
/// either way the filled copy and the records request still count.
#[tokio::test]
async fn a_slow_down_at_the_records_leaves_the_pdf_for_later() {
    media_in_process();
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    tokio::fs::create_dir_all(&cache).await.unwrap();
    let (first, second) = (tmp.path().join("first"), tmp.path().join("second"));
    let mut destinations = title_named_destinations(&first, Arc::default());
    let mut other = title_named_destinations(&second, Arc::default())
        .items
        .remove(0);
    other.id = DestinationId::new("second").unwrap();
    other.options.download_clips_bookmarks = true;
    destinations.items.push(other);
    destinations.multi_destination = MultiDestinationMode::SyncMissing;
    for item in &mut destinations.items {
        item.options.download_cover = false;
    }
    let job = job_id(&store).await;
    // With a record wanted the fill goes through the pipeline, without one
    // straight from one destination to the other.
    for (at, (answer, pdf_refused, record)) in [
        (Records::Sent, false, false),
        (Records::Sent, true, false),
        (Records::Throttled, false, false),
        (Records::Sent, false, true),
        (Records::Sent, true, true),
        (Records::Throttled, false, true),
    ]
    .into_iter()
    .enumerate()
    {
        destinations.items[1].options.save_metadata_json = record;
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RecordsStore::new(
            RealAudioSource {
                fetches: fetches.clone(),
                companion_pdf: pdf_refused
                    .then_some(StorePdf::Fails(FetchedPdf::RateLimited(None))),
                mp3: false,
                chapters: Vec::new(),
            },
            answer,
        );
        let product = format!("B00SLOW{at}");
        edition_book(&store, &product, "user-1", "Slow", None).await;
        let _ = std::fs::remove_dir_all(&second);
        std::fs::write(&second, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), &product, "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        std::fs::remove_file(&second).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        // The PDF is wanted only from now on.
        for item in &mut destinations.items {
            item.options.download_pdf = true;
        }
        let mut req = edition_req(&cache, job.clone(), &product, "user-1");
        req.options.download_pdf = true;
        // An earlier title of the run was slowed down, and the run waited:
        // that does not cost this one its PDF.
        req.slow_down.raise();
        let filled = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        for item in &mut destinations.items {
            item.options.download_pdf = false;
        }
        assert_eq!(source.asked(), [(record, true)]);
        assert!(!filled.written_keys.is_empty(), "the copy was made");
        let slowed = pdf_refused || answer == Records::Throttled;
        let pdf_counts = u32::from(!slowed);
        assert_eq!(filled.store_fetches, 1 + pdf_counts, "{at}");
        let pace = store
            .account_pace_state(source.plugin_key(), "user-1", chrono::Utc::now())
            .await
            .unwrap();
        assert!(pace.cooldown_until.is_some() || !slowed);
        let asked_for_pdf = fetches.load(Ordering::SeqCst) - 1;
        assert_eq!(
            asked_for_pdf,
            usize::from(answer == Records::Sent),
            "{answer:?}, record {record}"
        );
    }
}
