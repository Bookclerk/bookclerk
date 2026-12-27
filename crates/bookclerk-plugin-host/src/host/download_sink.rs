//! In-memory sink a `media_download` plugin streams downloaded images into.
//!
//! `MediaDownloader.downloadMedia` hands the guest a host-served `Destination`. The
//! guest puts the body for `urls[i]` under the key `i`. This sink is that
//! destination. It is deliberately narrow:
//!
//! - it accepts `put` only, and only for the keys `0..slots`, each once;
//! - a put reserves its slot before reading the body, so competing puts for
//!   one key fail at once instead of buffering in parallel;
//! - it refuses a body over the call's byte cap while reading it, so a guest
//!   can never make the host buffer more than `slots * max_bytes`;
//! - every other `Destination` method is `unsupported`.
//!
//! The bytes stay untrusted: callers sniff, decode and re-encode them before
//! anything stores or serves them.
//!
//! [`StreamSink`] is the same narrow destination for a single URL whose body
//! is not kept: each chunk is handed on to the host as it arrives (a store's
//! audio sample, which the media worker starts cutting before the download
//! ends).

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;

use bookclerk_integrations::{CoverHeaders, FetchedMedia, MediaBodyEvent};
use bookclerk_plugin_abi::download_sink_slot;
use bookclerk_plugin_sdk::{
    ByteRange, CopyResult, Destination, DownloadResult, ListOptions, ListPage, ObjectMetadata,
    PluginError, PutResult, ReadResult, WriteOptions,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

/// Bytes a [`StreamSink`] reads from the guest's body before handing them on.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// State of one sink slot.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Slot {
    /// No put has claimed the slot yet (or the last claim failed).
    Empty,
    /// A put is reading its body into this slot.
    Writing,
    /// The body the guest stored.
    Filled(Vec<u8>),
}

/// Shared state of one `downloadMedia` call's sink.
pub(crate) struct DownloadSink {
    /// Largest body accepted for one key, in bytes.
    max_bytes: u32,
    /// State of each index.
    slots: RefCell<Vec<Slot>>,
}

impl DownloadSink {
    /// A sink for `slots` URLs, each body at most `max_bytes`.
    ///
    /// # Arguments
    ///
    /// * `slots` - Number of requested URLs; valid keys are `0..slots`.
    /// * `max_bytes` - Largest body accepted for one key.
    pub(crate) fn new(slots: usize, max_bytes: u32) -> Rc<Self> {
        Rc::new(Self {
            max_bytes,
            slots: RefCell::new(vec![Slot::Empty; slots]),
        })
    }

    /// A boxed `Destination` handle onto this sink for the guest call.
    pub(crate) fn destination(self: &Rc<Self>) -> Box<dyn Destination> {
        Box::new(SinkHandle(Rc::clone(self)))
    }

    /// Pairs the guest's per-URL answers with the bodies it stored.
    ///
    /// A URL gets a body only when the guest said `stored` and a body arrived
    /// under its index. A `stored` answer without a body becomes an error, so
    /// a guest cannot claim success it did not deliver.
    ///
    /// # Arguments
    ///
    /// * `images` - The guest's answers, one per URL in request order (the
    ///   typed client has already checked the count and URLs).
    ///
    /// # Returns
    ///
    /// One [`FetchedMedia`] per answer, in order.
    pub(crate) fn take_fetched(&self, images: Vec<DownloadResult>) -> Vec<FetchedMedia> {
        let mut slots = self.slots.borrow_mut();
        images
            .into_iter()
            .enumerate()
            .map(|(index, image)| {
                let body = slots.get_mut(index).and_then(|slot| {
                    match std::mem::replace(slot, Slot::Empty) {
                        Slot::Filled(body) => Some(body),
                        Slot::Empty | Slot::Writing => None,
                    }
                });
                let delivered = body.is_some();
                fetched(image, body, delivered)
            })
            .collect()
    }

    /// Parses `key` as an empty slot index and reserves it for one put.
    ///
    /// # Returns
    ///
    /// A guard that puts the slot back to empty when dropped, unless the put
    /// fills it first.
    ///
    /// # Errors
    ///
    /// `invalid_params` for a key that is not a decimal index in range, or a
    /// slot another put is writing or has filled.
    fn reserve(self: &Rc<Self>, key: &str) -> Result<Reservation, PluginError> {
        let mut slots = self.slots.borrow_mut();
        let index = download_sink_slot(key, slots.len())
            .ok_or_else(|| PluginError::invalid_params(format!("cover sink has no key {key:?}")))?;
        match slots[index] {
            Slot::Empty => {}
            Slot::Writing => {
                return Err(PluginError::invalid_params(format!(
                    "cover sink key {key:?} is already being written"
                )))
            }
            Slot::Filled(_) => {
                return Err(PluginError::invalid_params(format!(
                    "cover sink key {key:?} was already written"
                )))
            }
        }
        slots[index] = Slot::Writing;
        Ok(Reservation {
            sink: Rc::clone(self),
            index,
            filled: false,
        })
    }
}

/// One guest answer as the caller sees it: `body` when it was kept, and
/// `delivered` when a body arrived under its index at all.
///
/// A `stored` answer without a delivered body becomes an error, so a guest
/// cannot claim success it did not deliver.
fn fetched(image: DownloadResult, body: Option<Vec<u8>>, delivered: bool) -> FetchedMedia {
    // The typed client refuses an answer that is both stored and not
    // modified.
    let (body, error, missing) = match (image.stored, delivered) {
        (true, true) => (body, None, false),
        (true, false) => (
            None,
            Some("plugin reported a body it never sent".into()),
            false,
        ),
        (false, _) if image.not_modified => (None, None, false),
        (false, _) => (
            None,
            Some(image.error.unwrap_or_else(|| "not fetched".into())),
            status_means_missing(image.status),
        ),
    };
    FetchedMedia {
        url: image.url,
        body,
        content_type: image.content_type,
        error,
        not_modified: !image.stored && image.not_modified,
        missing,
        complete_length: image.complete_length,
        headers: CoverHeaders {
            etag: image.etag,
            last_modified: image.last_modified,
            cache_control: image.cache_control,
            expires: image.expires,
            date: image.date,
            age: image.age,
        },
    }
}

/// Whether an HTTP status a guest reported for an unstored URL says the
/// media does not exist: `404 Not Found` or `410 Gone`.
///
/// # Arguments
///
/// * `status` - The guest's `DownloadResult.status`, untrusted; `None` when
///   the server never answered or the guest did not say.
fn status_means_missing(status: Option<u16>) -> bool {
    matches!(status, Some(404 | 410))
}

/// One put's claim on a slot; releases it on failure or cancellation.
struct Reservation {
    /// The sink the slot belongs to.
    sink: Rc<DownloadSink>,
    /// Index of the reserved slot.
    index: usize,
    /// Whether [`Reservation::fill`] stored a body.
    filled: bool,
}

impl Reservation {
    /// Stores `body` in the reserved slot.
    fn fill(mut self, body: Vec<u8>) {
        self.sink.slots.borrow_mut()[self.index] = Slot::Filled(body);
        self.filled = true;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.filled {
            self.sink.slots.borrow_mut()[self.index] = Slot::Empty;
        }
    }
}

/// `Destination` handle the guest call writes through.
struct SinkHandle(Rc<DownloadSink>);

#[async_trait::async_trait(?Send)]
impl Destination for SinkHandle {
    async fn head(&self, _key: &str) -> Result<Option<ObjectMetadata>, PluginError> {
        Err(PluginError::unsupported("head"))
    }

    async fn list(&self, _options: ListOptions) -> Result<ListPage, PluginError> {
        Err(PluginError::unsupported("list"))
    }

    async fn get(&self, _key: &str, _range: Option<ByteRange>) -> Result<ReadResult, PluginError> {
        Err(PluginError::unsupported("get"))
    }

    async fn put(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> Result<PutResult, PluginError> {
        if options.stage_only {
            return Err(PluginError::unsupported("staged cover writes"));
        }
        let reservation = self.0.reserve(key)?;
        let max = u64::from(self.0.max_bytes);
        if options.content_length.is_some_and(|len| len > max) {
            return Err(too_large(max));
        }
        let mut bytes = Vec::new();
        // One byte past the cap tells an oversized body from one that fits.
        body.take(max.saturating_add(1))
            .read_to_end(&mut bytes)
            .await
            .map_err(|err| PluginError::internal(format!("reading cover body: {err}")))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max {
            return Err(too_large(max));
        }
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        reservation.fill(bytes);
        Ok(PutResult {
            key: key.to_string(),
            bytes_written: size,
            ..PutResult::default()
        })
    }

    async fn copy(&self, _from: &str, _to: &str) -> Result<CopyResult, PluginError> {
        Err(PluginError::unsupported("copy"))
    }

    async fn delete(&self, _key: &str) -> Result<(), PluginError> {
        Err(PluginError::unsupported("delete"))
    }
}

/// State of a [`StreamSink`]'s one body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamSlot {
    /// No put has claimed it yet (or the last claim failed).
    Empty,
    /// A put is handing its body on.
    Writing,
    /// The whole body was handed on.
    Delivered,
}

/// Sink of a `downloadMedia` call for one URL whose body goes to the host
/// as it arrives ([`bookclerk_integrations::Integration::stream_media`]).
///
/// Like [`DownloadSink`] it takes `put` only, for key `0` only and once, and
/// refuses a body over the call's byte cap while reading it; it keeps none
/// of the body.
pub(crate) struct StreamSink {
    /// Largest body accepted, in bytes.
    max_bytes: u32,
    /// Where the body goes.
    body: mpsc::Sender<MediaBodyEvent>,
    /// The body's state.
    slot: RefCell<StreamSlot>,
}

impl StreamSink {
    /// A sink for one URL's body of at most `max_bytes`, handed to `body`.
    pub(crate) fn new(max_bytes: u32, body: mpsc::Sender<MediaBodyEvent>) -> Rc<Self> {
        Rc::new(Self {
            max_bytes,
            body,
            slot: RefCell::new(StreamSlot::Empty),
        })
    }

    /// A boxed `Destination` handle onto this sink for the guest call.
    pub(crate) fn destination(self: &Rc<Self>) -> Box<dyn Destination> {
        Box::new(StreamHandle(Rc::clone(self)))
    }

    /// The guest's answers as the caller sees them: none carries a body
    /// (it went to the channel), and a `stored` answer whose body did not
    /// arrive whole carries an error.
    pub(crate) fn take_fetched(&self, images: Vec<DownloadResult>) -> Vec<FetchedMedia> {
        let delivered = *self.slot.borrow() == StreamSlot::Delivered;
        images
            .into_iter()
            .enumerate()
            .map(|(index, image)| fetched(image, None, index == 0 && delivered))
            .collect()
    }

    /// Hands `body` on to the host chunk by chunk.
    ///
    /// # Errors
    ///
    /// `payload_too_large` past the byte cap, `internal` when the body
    /// cannot be read or the host stopped reading.
    async fn pass_on(
        &self,
        mut body: Pin<Box<dyn AsyncRead + Send>>,
        content_length: Option<u64>,
    ) -> Result<u64, PluginError> {
        let max = u64::from(self.max_bytes);
        let gone = || PluginError::internal("the host stopped reading the sample");
        self.body
            .send(MediaBodyEvent::Begin { content_length })
            .await
            .map_err(|_| gone())?;
        let mut total = 0_u64;
        loop {
            let mut chunk = vec![0_u8; STREAM_CHUNK_BYTES];
            let read = body
                .read(&mut chunk)
                .await
                .map_err(|err| PluginError::internal(format!("reading media body: {err}")))?;
            if read == 0 {
                return Ok(total);
            }
            total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
            if total > max {
                return Err(too_large(max));
            }
            chunk.truncate(read);
            self.body
                .send(MediaBodyEvent::Bytes(chunk))
                .await
                .map_err(|_| gone())?;
        }
    }
}

/// `Destination` handle the guest call writes a streamed body through.
struct StreamHandle(Rc<StreamSink>);

#[async_trait::async_trait(?Send)]
impl Destination for StreamHandle {
    async fn head(&self, _key: &str) -> Result<Option<ObjectMetadata>, PluginError> {
        Err(PluginError::unsupported("head"))
    }

    async fn list(&self, _options: ListOptions) -> Result<ListPage, PluginError> {
        Err(PluginError::unsupported("list"))
    }

    async fn get(&self, _key: &str, _range: Option<ByteRange>) -> Result<ReadResult, PluginError> {
        Err(PluginError::unsupported("get"))
    }

    async fn put(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> Result<PutResult, PluginError> {
        if options.stage_only {
            return Err(PluginError::unsupported("staged media writes"));
        }
        download_sink_slot(key, 1)
            .ok_or_else(|| PluginError::invalid_params(format!("media sink has no key {key:?}")))?;
        {
            let mut slot = self.0.slot.borrow_mut();
            if *slot != StreamSlot::Empty {
                return Err(PluginError::invalid_params(format!(
                    "media sink key {key:?} was already written"
                )));
            }
            *slot = StreamSlot::Writing;
        }
        let max = u64::from(self.0.max_bytes);
        if options.content_length.is_some_and(|len| len > max) {
            *self.0.slot.borrow_mut() = StreamSlot::Empty;
            return Err(too_large(max));
        }
        // A failed or cancelled put leaves the body unfinished: the host
        // saw a beginning with no whole body, and the answer says so.
        let outcome = self.0.pass_on(body, options.content_length).await;
        *self.0.slot.borrow_mut() = match outcome {
            Ok(_) => StreamSlot::Delivered,
            Err(_) => StreamSlot::Writing,
        };
        let size = outcome?;
        Ok(PutResult {
            key: key.to_string(),
            bytes_written: size,
            ..PutResult::default()
        })
    }

    async fn copy(&self, _from: &str, _to: &str) -> Result<CopyResult, PluginError> {
        Err(PluginError::unsupported("copy"))
    }

    async fn delete(&self, _key: &str) -> Result<(), PluginError> {
        Err(PluginError::unsupported("delete"))
    }
}

/// The error for a body over the call's byte cap.
fn too_large(max: u64) -> PluginError {
    PluginError::payload_too_large(format!("cover body exceeds {max} bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Polls `fut` once with a no-op waker.
    fn poll_once<F: std::future::Future>(fut: Pin<&mut F>) -> std::task::Poll<F::Output> {
        fut.poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    }

    fn body(bytes: &'static [u8]) -> Pin<Box<dyn AsyncRead + Send>> {
        Box::pin(bytes)
    }

    fn image(url: &str, stored: bool, error: Option<&str>) -> DownloadResult {
        DownloadResult {
            url: url.into(),
            stored,
            content_type: stored.then(|| "image/png".into()),
            error: error.map(Into::into),
            ..DownloadResult::default()
        }
    }

    #[tokio::test]
    async fn stores_each_index_once_within_the_cap() {
        let sink = DownloadSink::new(3, 4);
        let dest = sink.destination();
        let put = dest
            .put("0", body(b"abcd"), WriteOptions::default())
            .await
            .expect("fits");
        assert_eq!(put.bytes_written, 4);
        let again = dest
            .put("0", body(b"x"), WriteOptions::default())
            .await
            .expect_err("second write");
        assert!(again.message.contains("already written"));
        for key in ["3", "01", "-1", "+1", " 1", "a", ""] {
            dest.put(key, body(b"x"), WriteOptions::default())
                .await
                .expect_err("not a slot");
        }
        let big = dest
            .put("1", body(b"abcde"), WriteOptions::default())
            .await
            .expect_err("one byte over");
        assert_eq!(
            big.code,
            bookclerk_plugin_sdk::PluginErrorCode::PayloadTooLarge
        );
        let declared = dest
            .put(
                "1",
                body(b"a"),
                WriteOptions {
                    content_length: Some(5),
                    ..WriteOptions::default()
                },
            )
            .await
            .expect_err("declared length over the cap");
        assert_eq!(
            declared.code,
            bookclerk_plugin_sdk::PluginErrorCode::PayloadTooLarge
        );
        let staged = dest
            .put(
                "1",
                body(b"a"),
                WriteOptions {
                    stage_only: true,
                    ..WriteOptions::default()
                },
            )
            .await
            .expect_err("staging");
        assert_eq!(
            staged.code,
            bookclerk_plugin_sdk::PluginErrorCode::Unsupported
        );
        dest.put("2", body(b""), WriteOptions::default())
            .await
            .expect("empty body fits");

        let fetched = sink.take_fetched(vec![
            image("https://a", true, None),
            image("https://b", false, Some("HTTP 404")),
            image("https://c", true, None),
        ]);
        assert_eq!(fetched[0].body.as_deref(), Some(&b"abcd"[..]));
        assert_eq!(fetched[0].content_type.as_deref(), Some("image/png"));
        assert_eq!(fetched[1].body, None);
        assert_eq!(fetched[1].error.as_deref(), Some("HTTP 404"));
        assert_eq!(fetched[2].body.as_deref(), Some(&b""[..]));
    }

    #[tokio::test]
    async fn answers_without_bodies_become_errors() {
        let sink = DownloadSink::new(2, 8);
        sink.destination()
            .put("1", body(b"late"), WriteOptions::default())
            .await
            .expect("stored");
        let fetched = sink.take_fetched(vec![
            image("https://a", true, None),
            image("https://b", false, None),
        ]);
        assert_eq!(fetched[0].body, None);
        assert!(fetched[0]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("never sent")));
        // A body the guest did not claim is dropped.
        assert_eq!(fetched[1].body, None);
        assert_eq!(fetched[1].error.as_deref(), Some("not fetched"));
    }

    #[tokio::test]
    async fn not_modified_answers_and_headers_are_passed_on() {
        let sink = DownloadSink::new(2, 8);
        // A body under a not-modified answer is not the caller's.
        sink.destination()
            .put("0", body(b"late"), WriteOptions::default())
            .await
            .expect("stored");
        let fetched = sink.take_fetched(vec![
            DownloadResult {
                not_modified: true,
                etag: Some("\"v1\"".into()),
                cache_control: Some("max-age=60".into()),
                expires: Some("Thu, 01 Jan 2099 00:00:00 GMT".into()),
                date: Some("Thu, 01 Jan 2026 00:00:00 GMT".into()),
                age: Some("5".into()),
                last_modified: Some("Wed, 31 Dec 2025 00:00:00 GMT".into()),
                ..image("https://a", false, None)
            },
            image("https://b", false, Some("HTTP 500")),
        ]);
        assert!(fetched[0].not_modified);
        assert_eq!(fetched[0].body, None);
        assert_eq!(fetched[0].error, None);
        assert_eq!(
            fetched[0].headers,
            CoverHeaders {
                etag: Some("\"v1\"".into()),
                last_modified: Some("Wed, 31 Dec 2025 00:00:00 GMT".into()),
                cache_control: Some("max-age=60".into()),
                expires: Some("Thu, 01 Jan 2099 00:00:00 GMT".into()),
                date: Some("Thu, 01 Jan 2026 00:00:00 GMT".into()),
                age: Some("5".into()),
            }
        );
        assert!(!fetched[1].not_modified);
        assert_eq!(fetched[1].headers, CoverHeaders::default());
    }

    #[tokio::test]
    async fn only_a_not_found_or_gone_status_marks_a_url_missing() {
        let sink = DownloadSink::new(6, 8);
        sink.destination()
            .put("5", body(b"img"), WriteOptions::default())
            .await
            .expect("stored");
        let with_status = |url: &str, status: Option<u16>| DownloadResult {
            status,
            ..image(url, false, Some("HTTP error"))
        };
        let fetched = sink.take_fetched(vec![
            with_status("https://a", Some(404)),
            with_status("https://b", Some(410)),
            with_status("https://c", Some(500)),
            with_status("https://d", None),
            // A not-modified answer is never a miss, whatever status it says.
            DownloadResult {
                not_modified: true,
                status: Some(404),
                ..image("https://e", false, None)
            },
            // Nor is a stored body.
            DownloadResult {
                status: Some(404),
                ..image("https://f", true, None)
            },
        ]);
        let missing: Vec<bool> = fetched.iter().map(|media| media.missing).collect();
        assert_eq!(missing, [true, true, false, false, false, false]);
        assert_eq!(fetched[0].error.as_deref(), Some("HTTP error"));
        assert_eq!(fetched[5].body.as_deref(), Some(&b"img"[..]));
    }

    #[tokio::test]
    async fn a_put_reserves_its_slot_until_it_ends() {
        let sink = DownloadSink::new(1, 8);
        let dest = sink.destination();
        let (mut writer, reader) = tokio::io::duplex(16);
        let first = dest.put("0", Box::pin(reader), WriteOptions::default());
        tokio::pin!(first);
        // Start the first put; it blocks waiting for the rest of the body.
        assert!(poll_once(first.as_mut()).is_pending());
        let competing = dest
            .put("0", body(b"x"), WriteOptions::default())
            .await
            .expect_err("slot is in flight");
        assert!(competing.message.contains("being written"));
        use tokio::io::AsyncWriteExt;
        writer.write_all(b"abc").await.expect("write");
        drop(writer);
        first.await.expect("first put lands");
        assert_eq!(
            sink.take_fetched(vec![image("https://a", true, None)])[0]
                .body
                .as_deref(),
            Some(&b"abc"[..])
        );

        // A failed or cancelled put releases the slot for a retry.
        let sink = DownloadSink::new(1, 2);
        let dest = sink.destination();
        dest.put("0", body(b"abc"), WriteOptions::default())
            .await
            .expect_err("too large");
        let (_writer, reader) = tokio::io::duplex(16);
        {
            let pending = dest.put("0", Box::pin(reader), WriteOptions::default());
            tokio::pin!(pending);
            assert!(poll_once(pending.as_mut()).is_pending());
        }
        dest.put("0", body(b"ok"), WriteOptions::default())
            .await
            .expect("retry after failure and cancellation");
    }

    #[tokio::test]
    async fn other_methods_are_unsupported() {
        let dest = DownloadSink::new(1, 8).destination();
        assert!(dest.head("0").await.is_err());
        assert!(dest.list(ListOptions::default()).await.is_err());
        assert!(dest.get("0", None).await.is_err());
        assert!(dest.copy("0", "1").await.is_err());
        assert!(dest.delete("0").await.is_err());
    }

    /// Drains what a stream sink handed on.
    fn drain(rx: &mut mpsc::Receiver<MediaBodyEvent>) -> Vec<MediaBodyEvent> {
        let mut seen = Vec::new();
        while let Ok(event) = rx.try_recv() {
            seen.push(event);
        }
        seen
    }

    #[tokio::test]
    async fn a_stream_sink_hands_one_body_on_as_it_arrives() {
        let (tx, mut rx) = mpsc::channel(64);
        let sink = StreamSink::new(8, tx);
        let dest = sink.destination();
        for key in ["1", "01", "a", ""] {
            dest.put(key, body(b"x"), WriteOptions::default())
                .await
                .expect_err("not the one slot");
        }
        let put = dest
            .put(
                "0",
                body(b"abcd"),
                WriteOptions {
                    content_length: Some(4),
                    ..WriteOptions::default()
                },
            )
            .await
            .expect("fits");
        assert_eq!(put.bytes_written, 4);
        assert_eq!(
            drain(&mut rx),
            vec![
                MediaBodyEvent::Begin {
                    content_length: Some(4)
                },
                MediaBodyEvent::Bytes(b"abcd".to_vec()),
            ]
        );
        dest.put("0", body(b"x"), WriteOptions::default())
            .await
            .expect_err("written once");
        let fetched = sink.take_fetched(vec![image("https://a", true, None)]);
        assert_eq!(fetched[0].body, None);
        assert_eq!(fetched[0].error, None);
    }

    #[tokio::test]
    async fn a_stream_sink_refuses_a_body_over_the_cap() {
        let (tx, mut rx) = mpsc::channel(64);
        let sink = StreamSink::new(4, tx);
        let dest = sink.destination();
        let declared = dest
            .put(
                "0",
                body(b"a"),
                WriteOptions {
                    content_length: Some(5),
                    ..WriteOptions::default()
                },
            )
            .await
            .expect_err("declared over the cap");
        assert_eq!(
            declared.code,
            bookclerk_plugin_sdk::PluginErrorCode::PayloadTooLarge
        );
        assert!(drain(&mut rx).is_empty(), "nothing begins");
        let big = dest
            .put("0", body(b"abcde"), WriteOptions::default())
            .await
            .expect_err("one byte over");
        assert_eq!(
            big.code,
            bookclerk_plugin_sdk::PluginErrorCode::PayloadTooLarge
        );
        // A body cut off is no body, whatever the guest says.
        let fetched = sink.take_fetched(vec![image("https://a", true, None)]);
        assert!(fetched[0]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("never sent")));
    }

    #[tokio::test]
    async fn a_stream_sink_stops_when_the_host_stops_reading() {
        let (tx, rx) = mpsc::channel(64);
        drop(rx);
        let sink = StreamSink::new(8, tx);
        let err = sink
            .destination()
            .put("0", body(b"abc"), WriteOptions::default())
            .await
            .expect_err("nobody reads");
        assert!(err.message.contains("stopped reading"));
        let fetched = sink.take_fetched(vec![image("https://a", false, Some("HTTP 500"))]);
        assert_eq!(fetched[0].error.as_deref(), Some("HTTP 500"));
    }
}
