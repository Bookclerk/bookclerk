//! Tests for adding a copy to a stored book.

use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

use super::super::tests::{
    edition_book, edition_req, job_id, media_in_process, mp3_frame_shape, output_copy, short_id,
    test_store, title_named_destinations, walk, RealAudioSource,
};
use super::*;
use crate::pipeline::acquire_book;
use bookclerk_storage::{
    ByteRange, ListPage, LocalFsBackend, ObjectInfo, ObjectMeta, ObjectProbe, PutStreamResult,
};
use bytes::Bytes;

/// Stores `product_id` as an M4B through a whole acquire into `root`, and
/// returns the request that names it, the destinations and the main key.
async fn stored_book(
    store: &LibraryStore,
    cache: &Path,
    root: &Path,
    product_id: &str,
) -> (AcquireRequest, AcquireDestinations, String) {
    let mut destinations = title_named_destinations(root, Arc::new(AtomicUsize::new(0)));
    for item in &mut destinations.items {
        item.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
    }
    let source = RealAudioSource {
        fetches: Arc::new(AtomicUsize::new(0)),
        companion_pdf: None,
        mp3: false,
        chapters: Vec::new(),
    };
    let job = job_id(store).await;
    let mut req = edition_req(cache, job, product_id, "user-1");
    req.options = destinations.primary_destination().options.clone();
    let result = acquire_book(store, &destinations, req.clone(), &source)
        .await
        .expect("the book is stored");
    (req, destinations, result.storage_key)
}

/// A convert adds the copy beside the original, from the stored M4B,
/// under a folder named after the copy, records it as that copy, and
/// leaves the title's key alone; a second convert finds it.
#[tokio::test]
async fn a_convert_adds_the_copy_beside_the_original() {
    media_in_process();
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    tokio::fs::create_dir_all(&cache).await.unwrap();
    let root = tmp.path().join("local");
    let uuid = edition_book(&store, "B00CONV", "user-1", "Twin", None).await;
    let id = short_id(&store, &uuid).await;
    let (req, destinations, main_key) = stored_book(&store, &cache, &root, "B00CONV").await;
    assert!(main_key.ends_with(".m4b"), "{main_key}");

    let copy = output_copy("mp3:64k-mono");
    let result = convert_copy(&store, &destinations, req.clone(), &copy)
        .await
        .expect("the copy is made");
    assert!(!result.matched_existing);
    assert_eq!(result.store_fetches, 0, "no store is asked");
    let folder = format!("mp3 64k-mono/Twin [{id}]/");
    assert!(
        result.storage_key.starts_with(&folder) && result.storage_key.ends_with(".mp3"),
        "{}",
        result.storage_key
    );
    let bytes = std::fs::read(root.join(&result.storage_key)).unwrap();
    assert_eq!(mp3_frame_shape(&bytes), Some((64, true)));
    assert_eq!(
        store
            .edition_file_copy("local", &result.storage_key)
            .await
            .unwrap(),
        Some(copy.clone())
    );
    assert_eq!(
        store.edition_file_copy("local", &main_key).await.unwrap(),
        Some(output_copy("m4b:original")),
        "the original stays"
    );
    let title = store
        .acquire_title("audible", "user-1", "us", "B00CONV")
        .await
        .unwrap()
        .expect("the title");
    assert_eq!(
        title.storage_key.as_deref(),
        Some(main_key.as_str()),
        "the title's key is still the original's"
    );
    assert!(root.join(&main_key).exists());
    let pdfs = walk(&root)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "pdf"))
        .count();
    assert_eq!(pdfs, 0);
    let scratch: Vec<_> = std::fs::read_dir(cache.join("acquire"))
        .map(|dir| dir.map(|entry| entry.unwrap().path()).collect())
        .unwrap_or_default();
    assert!(scratch.is_empty(), "scratch was cleaned: {scratch:?}");

    let again = convert_copy(&store, &destinations, req.clone(), &copy)
        .await
        .unwrap();
    assert!(again.matched_existing, "the copy exists already");
    assert_eq!(again.storage_key, result.storage_key);

    let mut forced = req;
    forced.force = true;
    let remade = convert_copy(&store, &destinations, forced, &copy)
        .await
        .unwrap();
    assert!(!remade.matched_existing, "force makes it again");
}

/// A convert refuses what is not a new copy, and a book not stored.
#[tokio::test]
async fn a_convert_refuses_what_it_cannot_make() {
    media_in_process();
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    tokio::fs::create_dir_all(&cache).await.unwrap();
    let root = tmp.path().join("local");
    edition_book(&store, "B00CONV2", "user-1", "Twin", None).await;
    let (req, destinations, _) = stored_book(&store, &cache, &root, "B00CONV2").await;

    for (copy, said) in [
        ("original:original", "new encoding"),
        ("m4b:original", "main output"),
    ] {
        let err = convert_copy(&store, &destinations, req.clone(), &output_copy(copy))
            .await
            .unwrap_err();
        assert!(err.to_string().contains(said), "{copy}: {err}");
    }

    edition_book(&store, "B00NOTYET", "user-1", "Other", None).await;
    let job = req.job_id.clone().unwrap();
    let mut pending = edition_req(&cache, job, "B00NOTYET", "user-1");
    pending.options = destinations.primary_destination().options.clone();
    let err = convert_copy(&store, &destinations, pending, &output_copy("mp3:64k"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not stored yet"), "{err}");
}

/// The source is a copy kept as delivered or as an M4B before an encoded
/// one, the main output's before another, and the primary destination's.
#[test]
fn the_least_encoded_copy_is_the_source() {
    let file = |dest: &str, key: &str, copy: Option<&str>| ProbedAudioFile {
        position: None,
        destination: dest.into(),
        storage_key: key.into(),
        role: FileRole::Audio,
        copy: copy.map(output_copy),
        copy_language: None,
        probe: None,
        streams: Vec::new(),
    };
    let tmp = tempfile::tempdir().unwrap();
    let mut destinations = title_named_destinations(tmp.path(), Arc::new(AtomicUsize::new(0)));
    let mut phone = title_named_destinations(tmp.path(), Arc::new(AtomicUsize::new(0)))
        .items
        .remove(0);
    phone.id = bookclerk_config::DestinationId::new("phone").unwrap();
    destinations.items.push(phone);
    let main = output_copy("mp3:128k");
    let wanted = output_copy("opus:32k");
    let files = vec![
        file("phone", "p/a.m4b", Some("m4b:original")),
        file("local", "l/a.mp3", Some("mp3:128k")),
        file("local", "l/b.mp3", Some("mp3:64k")),
        file("local", "l/c.opus", Some("opus:32k")),
        file("gone", "g/a.m4b", Some("original:original")),
    ];
    let (dest, chosen) = source_copy(&files, &destinations, Some(&main), &wanted).unwrap();
    assert_eq!(dest.id.as_str(), "phone", "the M4B wins over the MP3s");
    assert_eq!(chosen.len(), 1);
    let (dest, chosen) = source_copy(&files[1..], &destinations, Some(&main), &wanted).unwrap();
    assert_eq!(
        (dest.id.as_str(), chosen[0].storage_key.as_str()),
        ("local", "l/a.mp3"),
        "then the main output"
    );
    assert!(
        source_copy(&files[3..], &destinations, Some(&main), &wanted).is_none(),
        "the wanted copy and a destination not here are never the source"
    );
}

/// Extensions come from the key's file name, letters and digits only.
#[test]
fn scratch_extensions_are_tame() {
    assert_eq!(extension_of("a/b/Book.M4B"), "m4b");
    assert_eq!(extension_of("a/b.dir/Book"), "bin");
    assert_eq!(extension_of("Book./../x"), "bin");
    assert_eq!(extension_of("Book.mp3?"), "mp3");
}

/// What a [`Cut`] destination says and sends when a file is read back.
#[derive(Clone, Copy)]
struct Body {
    /// Size it reports, in bytes; `None` is the file's own size.
    size: Option<u64>,
    /// Bytes it sends at most before the body ends without an error.
    sent: u64,
}

/// A local destination whose downloads end early, as a dropped connection
/// can look to a client: a body that is just shorter than announced.
struct Cut {
    /// Where the files are.
    inner: LocalFsBackend,
    /// How a read goes.
    body: Body,
}

#[async_trait::async_trait]
impl StorageBackend for Cut {
    fn name(&self) -> &'static str {
        "cut"
    }
    fn clone_box(&self) -> Box<dyn StorageBackend> {
        Box::new(Self {
            inner: self.inner.clone(),
            body: self.body,
        })
    }
    async fn put(&self, key: &str, data: Bytes, meta: ObjectMeta) -> bookclerk_storage::Result<()> {
        self.inner.put(key, data, meta).await
    }
    async fn get(&self, key: &str) -> bookclerk_storage::Result<Bytes> {
        self.inner.get(key).await
    }
    async fn exists(&self, key: &str) -> bookclerk_storage::Result<bool> {
        self.inner.exists(key).await
    }
    async fn list(&self, prefix: &str) -> bookclerk_storage::Result<Vec<ObjectInfo>> {
        self.inner.list(prefix).await
    }
    async fn probe(&self, key: &str) -> bookclerk_storage::Result<ObjectProbe> {
        self.inner.probe(key).await
    }
    async fn copy(&self, from: &str, to: &str) -> bookclerk_storage::Result<()> {
        self.inner.copy(from, to).await
    }
    async fn delete(&self, key: &str) -> bookclerk_storage::Result<()> {
        self.inner.delete(key).await
    }
    async fn list_page(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> bookclerk_storage::Result<ListPage> {
        self.inner.list_page(prefix, cursor, limit).await
    }
    async fn get_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
    ) -> bookclerk_storage::Result<(
        ObjectProbe,
        std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
    )> {
        let (mut probe, body) = self.inner.get_stream(key, range).await?;
        probe.size = self.body.size.unwrap_or(probe.size);
        let body = tokio::io::AsyncReadExt::take(body, self.body.sent);
        Ok((probe, Box::pin(body)))
    }
    async fn put_stream(
        &self,
        key: &str,
        body: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
        meta: ObjectMeta,
    ) -> bookclerk_storage::Result<PutStreamResult> {
        self.inner.put_stream(key, body, meta).await
    }
}

/// A download is whole only when it is as long as the destination said and
/// fits what is left for scratch; anything else is an error, never a short
/// file that converts into a short book.
#[tokio::test]
async fn a_download_of_another_length_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let inner = LocalFsBackend::new(tmp.path().join("store")).unwrap();
    let file = Bytes::from(vec![7u8; 100_000]);
    inner
        .put("book.m4b", file.clone(), ObjectMeta::default())
        .await
        .unwrap();
    let path = tmp.path().join("scratch.m4b");
    let all = u64::MAX;
    for (size, sent, budget, want) in [
        (None, all, 100_000, Ok(100_000)),
        // A destination that reports no size is taken at its word.
        (Some(0), all, 100_000, Ok(100_000)),
        (None, 99_999, 200_000, Err("read 99999 bytes")),
        (None, 65_536, 200_000, Err("read 65536 bytes")),
        (None, 0, 200_000, Err("read 0 bytes")),
        (Some(0), 0, 200_000, Err("is empty")),
        (Some(99_999), all, 200_000, Err("which is 99999 bytes")),
        (None, all, 99_999, Err("99999 are left for scratch")),
        // It says less than it sends.
        (Some(0), all, 99_999, Err("read 100000 bytes")),
        (Some(10), all, 99_999, Err("which is 10 bytes")),
    ] {
        let case = format!("size {size:?}, sent {sent}, budget {budget}");
        let backend = Cut {
            inner: inner.clone(),
            body: Body { size, sent },
        };
        let got = download_capped(&backend, "book.m4b", &path, budget).await;
        match (got, want) {
            (Ok(got), Ok(want)) => {
                assert_eq!(got, want, "{case}");
                assert_eq!(std::fs::read(&path).unwrap(), file, "{case}");
            }
            (Err(err), Err(want)) => {
                assert!(err.to_string().contains(want), "{case}: {err}");
            }
            (got, want) => panic!("{case}: {got:?}, not {want:?}"),
        }
    }
}

/// A convert whose source download is cut off makes no copy: nothing is
/// stored or recorded, the original stays, no scratch is left, and the next
/// try over a good connection succeeds.
#[tokio::test]
async fn a_convert_of_a_cut_off_download_makes_no_copy() {
    media_in_process();
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    tokio::fs::create_dir_all(&cache).await.unwrap();
    let root = tmp.path().join("local");
    edition_book(&store, "B00CUT", "user-1", "Twin", None).await;
    let (req, mut destinations, main_key) = stored_book(&store, &cache, &root, "B00CUT").await;
    let copy = output_copy("mp3:64k-mono");
    let before = walk(&root);
    let whole = std::fs::metadata(root.join(&main_key)).unwrap().len();

    let good = destinations.items[0].backend.clone_box();
    destinations.items[0].backend = Box::new(Cut {
        inner: LocalFsBackend::new(root.clone()).unwrap(),
        body: Body {
            size: None,
            sent: whole - 1,
        },
    });
    let err = convert_copy(&store, &destinations, req.clone(), &copy)
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains(&format!("read {} bytes", whole - 1)),
        "{err}"
    );
    assert_eq!(walk(&root), before, "nothing was stored or removed");
    let title = store
        .acquire_title("audible", "user-1", "us", "B00CUT")
        .await
        .unwrap()
        .expect("the title");
    assert_eq!(title.storage_key.as_deref(), Some(main_key.as_str()));
    let files = store.edition_audio_files(&title.edition_id).await.unwrap();
    assert!(
        files.iter().all(|file| file.copy.as_ref() != Some(&copy)),
        "a copy was recorded"
    );
    let scratch: Vec<_> = std::fs::read_dir(cache.join("acquire"))
        .map(|dir| dir.map(|entry| entry.unwrap().path()).collect())
        .unwrap_or_default();
    assert!(scratch.is_empty(), "scratch was left: {scratch:?}");

    destinations.items[0].backend = good;
    let made = convert_copy(&store, &destinations, req, &copy)
        .await
        .unwrap();
    assert!(!made.matched_existing);
}
