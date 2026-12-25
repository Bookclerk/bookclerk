//! Streamed `fetchTitle` results: each fetched file travels as metadata plus
//! a lazy `ByteSource` body, which the host drains into its own work folder.
//!
//! A storefront answers `fetchTitle` with a [`PlainFetch`] whose
//! [`FetchedStream`]s carry a [`FetchBody`]: a reader, or a function that
//! opens one on the host's first pull (so a guest holds at most one open
//! transfer while the host drains the files in list order). On the host
//! side the same type wraps the guest's `ByteSource` until the drain opens
//! it. These types carry capabilities, so they are hand-written here rather
//! than generated with the rest of the typed payloads.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::Mutex;

use crate::generated::{
    read_chapter_marker, write_chapter_marker, ChapterKind, ChapterMarker, FetchedFileRole,
    MediaKind,
};
use crate::limits::MAX_STREAM_WINDOW_BYTES;
use crate::plugin_capnp::{byte_source, fetch_title_reply, fetched_stream, plain_fetch};
use crate::{PluginError, Result};

/// A fetched file's bytes, read from [`FetchedStream::start_offset`] to the
/// end of the file.
pub type FetchReader = Pin<Box<dyn AsyncRead + Send>>;

/// The future a lazy [`FetchBody`] runs to open its reader.
pub type FetchOpenFuture = Pin<Box<dyn Future<Output = Result<FetchReader>>>>;

/// The body of one fetched file.
///
/// A guest builds it with [`FetchBody::reader`], [`FetchBody::bytes`] or
/// [`FetchBody::lazy`]; the host receives the guest's `ByteSource` and opens
/// it with [`FetchBody::open`] when it drains that file.
pub struct FetchBody(BodyInner);

/// Where a [`FetchBody`]'s bytes come from.
enum BodyInner {
    /// A function that opens the reader on the first pull.
    Open(Box<dyn FnOnce() -> FetchOpenFuture>),
    /// The guest's `ByteSource`, as the host received it.
    Remote(byte_source::Client),
}

impl FetchBody {
    /// A body that reads from `reader`, already open.
    ///
    /// # Arguments
    ///
    /// * `reader` - The file's bytes from the stream's start offset.
    ///
    /// # Returns
    ///
    /// The body.
    #[must_use]
    pub fn reader(reader: FetchReader) -> Self {
        Self::lazy(move || async move { Ok(reader) })
    }

    /// A body holding `bytes` in memory (a cover, a catalog record).
    ///
    /// # Arguments
    ///
    /// * `bytes` - The whole file from the stream's start offset.
    ///
    /// # Returns
    ///
    /// The body.
    #[must_use]
    pub fn bytes(bytes: Vec<u8>) -> Self {
        Self::reader(Box::pin(std::io::Cursor::new(bytes)))
    }

    /// A body that runs `open` on the host's first pull, so the transfer
    /// starts only when the host drains this file.
    ///
    /// # Arguments
    ///
    /// * `open` - Opens the file's reader (a ranged HTTP download, a
    ///   decrypting reader); its error ends the drain of this file.
    ///
    /// # Returns
    ///
    /// The body.
    #[must_use]
    pub fn lazy<F, Fut>(open: F) -> Self
    where
        F: FnOnce() -> Fut + 'static,
        Fut: Future<Output = Result<FetchReader>> + 'static,
    {
        Self(BodyInner::Open(Box::new(move || Box::pin(open()))))
    }

    /// Opens the body for reading.
    ///
    /// On the host this starts pulling the guest's `ByteSource`; on a guest
    /// (or in a test) it runs the opener.
    ///
    /// # Returns
    ///
    /// The file's bytes from the stream's start offset.
    ///
    /// # Errors
    ///
    /// Returns the opener's error. A failed pull of a remote body surfaces
    /// as a read error of the returned reader, never as a clean end.
    pub async fn open(self) -> Result<FetchReader> {
        match self.0 {
            BodyInner::Open(open) => open().await,
            BodyInner::Remote(client) => Ok(crate::rpc::async_read_from_byte_source(
                client,
                MAX_STREAM_WINDOW_BYTES,
            )),
        }
    }

    /// The `ByteSource` capability that serves this body, opening it on the
    /// first pull.
    ///
    /// # Returns
    ///
    /// A client to hand over in a Cap'n Proto message.
    #[must_use]
    pub fn into_byte_source(self) -> byte_source::Client {
        match self.0 {
            BodyInner::Open(open) => capnp_rpc::new_client(LazyByteSource {
                state: Mutex::new(LazyState::Unopened(Some(open))),
            }),
            BodyInner::Remote(client) => client,
        }
    }
}

impl fmt::Debug for FetchBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            BodyInner::Open(_) => f.write_str("FetchBody::Local"),
            BodyInner::Remote(_) => f.write_str("FetchBody::Remote"),
        }
    }
}

impl Default for FetchBody {
    /// An empty body.
    fn default() -> Self {
        Self::bytes(Vec::new())
    }
}

/// Progress of a [`LazyByteSource`].
enum LazyState {
    /// Not pulled yet; holds the opener until the first pull takes it.
    Unopened(Option<Box<dyn FnOnce() -> FetchOpenFuture>>),
    /// Opened; pulls read from here.
    Open(FetchReader),
    /// The opener failed or the reader ended; later pulls report the end.
    Finished,
}

/// The error a failed body read sends the host: the guest's own
/// [`PluginError`] when the reader failed with one (so a store's
/// `rate_limited` keeps its code and retry delay), else `unavailable`.
///
/// # Arguments
///
/// * `err` - The read's error.
fn read_error(err: std::io::Error) -> PluginError {
    let message = err.to_string();
    match err
        .into_inner()
        .and_then(|inner| inner.downcast::<PluginError>().ok())
    {
        Some(guest) => *guest,
        None => PluginError::unavailable(format!("fetched file read: {message}")),
    }
}

/// Serves a [`FetchBody`] as a `ByteSource`, opening it on the first pull.
struct LazyByteSource {
    /// The opener, the open reader, or the end.
    state: Mutex<LazyState>,
}

impl byte_source::Server for LazyByteSource {
    async fn pull(
        self: Rc<Self>,
        params: byte_source::PullParams,
        mut results: byte_source::PullResults,
    ) -> capnp::Result<()> {
        let max = params.get()?.get_max_bytes();
        let n = usize::try_from(max.clamp(1, MAX_STREAM_WINDOW_BYTES)).unwrap_or(1);
        let mut state = self.state.lock().await;
        let result = results.get().init_result();
        if let LazyState::Unopened(open) = &mut *state {
            let Some(open) = open.take() else {
                *state = LazyState::Finished;
                crate::rpc::write_error(
                    result.init_err(),
                    &PluginError::internal("fetched file opener already used"),
                );
                return Ok(());
            };
            match open().await {
                Ok(reader) => *state = LazyState::Open(reader),
                Err(err) => {
                    *state = LazyState::Finished;
                    crate::rpc::write_error(result.init_err(), &err);
                    return Ok(());
                }
            }
        }
        match &mut *state {
            LazyState::Open(reader) => {
                let mut buf = vec![0u8; n];
                match reader.read(&mut buf).await {
                    Ok(read) => {
                        buf.truncate(read);
                        let mut ok = result.init_ok();
                        ok.set_chunk(&buf);
                        ok.set_done(read == 0);
                        if read == 0 {
                            *state = LazyState::Finished;
                        }
                    }
                    Err(err) => {
                        *state = LazyState::Finished;
                        crate::rpc::write_error(result.init_err(), &read_error(err));
                    }
                }
            }
            LazyState::Finished | LazyState::Unopened(_) => {
                let mut ok = result.init_ok();
                ok.set_chunk(&[]);
                ok.set_done(true);
            }
        }
        Ok(())
    }
}

/// One file of a fetched title, streamed to the host (`FetchedStream`).
#[derive(Debug, Default)]
pub struct FetchedStream {
    /// Stable name of the file across attempts at the same title
    /// (`part-003`, `cover`): 1 to `maxFetchKeyBytes` of `[a-z0-9-]`, unique
    /// in the reply, never a path.
    pub key: String,
    /// What the file is to the edition.
    pub role: FetchedFileRole,
    /// MIME type when the guest knows it; the host sniffs the file either way.
    pub content_type: Option<String>,
    /// Part title (disc or chapter label), for a `part`.
    pub title: Option<String>,
    /// Playing time of the file in milliseconds, for audio, when known.
    pub duration_ms: Option<u64>,
    /// Total length of the file in bytes, when known.
    pub size: Option<u64>,
    /// Byte offset of the file where `body` begins: `0`, or the offset the
    /// host asked for in `FetchTitleParams.resume`.
    pub start_offset: u64,
    /// The file's bytes from `start_offset` to the end.
    pub body: FetchBody,
    /// Version of the file at the store (an ETag, a Last-Modified value, or a
    /// guest-chosen token), echoed in the next attempt's resume entry.
    pub validator: Option<String>,
}

/// Plain (DRM-free) fetch result: the edition's files as streams, plus what
/// the store says about them (`PlainFetch`).
#[derive(Debug, Default)]
pub struct PlainFetch {
    /// Carrier of what was fetched; one of the storefront's declared
    /// `MediaSupport.fetches`.
    pub media_kind: MediaKind,
    /// The title's files, streamed: ordered `part`s or one `whole` file,
    /// plus optional extras, at most `maxFetchedFiles`.
    pub files: Vec<FetchedStream>,
    /// Chapter markers; empty when unknown.
    pub chapters: Vec<ChapterMarker>,
    /// Retired: hosts ignore it. A companion PDF travels as a file of the
    /// `companionPdf` role.
    pub pdf_url: Option<String>,
    /// The account's credentials as the guest holds them after refreshing
    /// them during the fetch; `None` when nothing changed.
    pub refreshed_credentials: Option<Vec<u8>>,
    /// What `chapters` marks.
    pub chapter_kind: ChapterKind,
    /// Milliseconds of the store's own timeline the guest cut from the
    /// start of these files (a brand intro); 0 when nothing was cut.
    pub lead_in_cut_ms: u64,
    /// Milliseconds of the store's own timeline the guest cut from the end
    /// of these files (a brand outro); 0 when nothing was cut.
    pub tail_cut_ms: u64,
}

/// Converts a list length to a Cap'n Proto list size.
///
/// # Errors
///
/// Fails when `len` does not fit in a `u32`.
fn list_len(len: usize) -> capnp::Result<u32> {
    u32::try_from(len).map_err(|_| capnp::Error::failed("list too long".into()))
}

/// Reads an `$optional` text field: empty means absent.
///
/// # Errors
///
/// Fails when the text is not valid UTF-8.
fn opt_text(t: capnp::text::Reader<'_>) -> capnp::Result<Option<String>> {
    let s = t.to_string()?;
    Ok((!s.is_empty()).then_some(s))
}

/// Reads an `$optional` number: zero means absent.
fn opt_num(v: u64) -> Option<u64> {
    (v != 0).then_some(v)
}

/// Encodes `v` onto `b`, handing its body over as a capability when
/// `bodies` is set (a standalone message has no capability table, so its
/// body pointers stay null).
///
/// # Errors
///
/// Returns a Cap'n Proto error when a field cannot be encoded.
fn write_fetched_stream(
    mut b: fetched_stream::Builder<'_>,
    v: FetchedStream,
    bodies: bool,
) -> capnp::Result<()> {
    b.set_key(&v.key);
    b.set_role(v.role.into());
    if let Some(value) = &v.content_type {
        b.set_content_type(value);
    }
    if let Some(value) = &v.title {
        b.set_title(value);
    }
    if let Some(value) = v.duration_ms {
        b.set_duration_ms(value);
    }
    if let Some(value) = v.size {
        b.set_size(value);
    }
    b.set_start_offset(v.start_offset);
    if let Some(value) = &v.validator {
        b.set_validator(value);
    }
    if bodies {
        b.set_body(v.body.into_byte_source());
    }
    Ok(())
}

/// Decodes a `FetchedStream`; with `bodies` false the body capability is not
/// read (a standalone message has no capability table) and stays empty.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a field is malformed.
fn read_fetched_stream(
    r: fetched_stream::Reader<'_>,
    bodies: bool,
) -> capnp::Result<FetchedStream> {
    let body = if bodies {
        FetchBody(BodyInner::Remote(r.get_body()?))
    } else {
        FetchBody::default()
    };
    Ok(FetchedStream {
        key: r.get_key()?.to_string()?,
        role: r.get_role()?.into(),
        content_type: opt_text(r.get_content_type()?)?,
        title: opt_text(r.get_title()?)?,
        duration_ms: opt_num(r.get_duration_ms()),
        size: opt_num(r.get_size()),
        start_offset: r.get_start_offset(),
        body,
        validator: opt_text(r.get_validator()?)?,
    })
}

/// Encodes a [`PlainFetch`], handing each file's body over as a capability.
///
/// # Arguments
///
/// * `b` - The `PlainFetch` builder.
/// * `v` - The reply; consumed, since bodies move into the message.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a field cannot be
/// encoded.
pub fn write_plain_fetch(b: plain_fetch::Builder<'_>, v: PlainFetch) -> capnp::Result<()> {
    write_plain_fetch_with(b, v, true)
}

/// Encodes a [`PlainFetch`], writing the body capabilities only when
/// `bodies` is set.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a list is too long or a field cannot be
/// encoded.
pub(crate) fn write_plain_fetch_with(
    mut b: plain_fetch::Builder<'_>,
    v: PlainFetch,
    bodies: bool,
) -> capnp::Result<()> {
    b.set_media_kind(v.media_kind.into());
    {
        let mut items = b.reborrow().init_files(list_len(v.files.len())?);
        for (i, item) in v.files.into_iter().enumerate() {
            write_fetched_stream(items.reborrow().get(list_len(i)?), item, bodies)?;
        }
    }
    {
        let mut items = b.reborrow().init_chapters(list_len(v.chapters.len())?);
        for (i, item) in v.chapters.iter().enumerate() {
            write_chapter_marker(items.reborrow().get(list_len(i)?), item)?;
        }
    }
    if let Some(value) = &v.pdf_url {
        b.set_pdf_url(value);
    }
    if let Some(value) = &v.refreshed_credentials {
        b.set_refreshed_credentials(value);
    }
    b.set_chapter_kind(v.chapter_kind.into());
    b.set_lead_in_cut_ms(v.lead_in_cut_ms);
    b.set_tail_cut_ms(v.tail_cut_ms);
    Ok(())
}

/// Decodes a [`PlainFetch`] received over RPC; each body wraps the guest's
/// `ByteSource` until [`FetchBody::open`].
///
/// # Errors
///
/// Returns a Cap'n Proto error when a field is malformed.
pub fn read_plain_fetch(r: plain_fetch::Reader<'_>) -> capnp::Result<PlainFetch> {
    read_plain_fetch_with(r, true)
}

/// Decodes a [`PlainFetch`], reading the body capabilities only when
/// `bodies` is set.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a field is malformed.
pub(crate) fn read_plain_fetch_with(
    r: plain_fetch::Reader<'_>,
    bodies: bool,
) -> capnp::Result<PlainFetch> {
    Ok(PlainFetch {
        media_kind: r.get_media_kind()?.into(),
        files: r
            .get_files()?
            .iter()
            .map(|item| read_fetched_stream(item, bodies))
            .collect::<capnp::Result<Vec<_>>>()?,
        chapters: r
            .get_chapters()?
            .iter()
            .map(read_chapter_marker)
            .collect::<capnp::Result<Vec<_>>>()?,
        pdf_url: opt_text(r.get_pdf_url()?)?,
        refreshed_credentials: {
            let d = r.get_refreshed_credentials()?;
            (!d.is_empty()).then(|| d.to_vec())
        },
        chapter_kind: r.get_chapter_kind()?.into(),
        lead_in_cut_ms: r.get_lead_in_cut_ms(),
        tail_cut_ms: r.get_tail_cut_ms(),
    })
}

/// Encodes a `FetchTitleReply` union from a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when a nested field cannot be encoded.
pub fn write_fetch_title_reply(
    b: fetch_title_reply::Builder<'_>,
    v: Result<PlainFetch>,
) -> capnp::Result<()> {
    match v {
        Ok(ok) => write_plain_fetch(b.init_ok(), ok),
        Err(err) => {
            crate::rpc::write_error(b.init_err(), &err);
            Ok(())
        }
    }
}

/// Decodes a `FetchTitleReply` union into a typed result.
///
/// # Errors
///
/// Returns a Cap'n Proto error when the union is unset or a field is malformed.
pub fn read_fetch_title_reply(
    r: fetch_title_reply::Reader<'_>,
) -> capnp::Result<Result<PlainFetch>> {
    match r.which()? {
        fetch_title_reply::Ok(ok) => Ok(Ok(read_plain_fetch(ok?)?)),
        fetch_title_reply::Err(err) => Ok(Err(crate::rpc::read_error(err?))),
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    async fn read_all(body: FetchBody) -> Vec<u8> {
        let mut reader = body.open().await.unwrap();
        let mut out = Vec::new();
        reader.read_to_end(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn local_bodies_open_to_their_bytes() {
        assert_eq!(
            read_all(FetchBody::bytes(b"cover".to_vec())).await,
            b"cover"
        );
        assert_eq!(read_all(FetchBody::default()).await, b"");
        let lazy = FetchBody::lazy(|| async {
            Ok(Box::pin(std::io::Cursor::new(b"part".to_vec())) as FetchReader)
        });
        assert_eq!(read_all(lazy).await, b"part");
    }

    #[tokio::test]
    async fn a_lazy_body_opens_on_the_first_pull_and_round_trips() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let flag = opened.clone();
                let body = FetchBody::lazy(move || async move {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(Box::pin(std::io::Cursor::new(vec![7u8; 3_000_000])) as FetchReader)
                });
                let client = body.into_byte_source();
                assert!(!opened.load(std::sync::atomic::Ordering::SeqCst));
                let remote = FetchBody(BodyInner::Remote(client));
                let bytes = read_all(remote).await;
                assert!(opened.load(std::sync::atomic::Ordering::SeqCst));
                assert_eq!(bytes.len(), 3_000_000);
            })
            .await;
    }

    /// A reader that never yields a byte and records when it is dropped.
    struct Stalled(std::sync::Arc<std::sync::atomic::AtomicBool>);

    impl tokio::io::AsyncRead for Stalled {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Pending
        }
    }

    impl Drop for Stalled {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn dropping_the_reader_cancels_a_stalled_pull() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let flag = dropped.clone();
                let body =
                    FetchBody::lazy(
                        move || async move { Ok(Box::pin(Stalled(flag)) as FetchReader) },
                    );
                let remote = FetchBody(BodyInner::Remote(body.into_byte_source()));
                let mut reader = remote.open().await.unwrap();
                let mut byte = [0u8; 1];
                // The guest opens the body and then stalls.
                let read = tokio::time::timeout(
                    std::time::Duration::from_millis(50),
                    reader.read(&mut byte),
                )
                .await;
                assert!(read.is_err(), "the stalled body yields nothing");
                drop(reader);
                for _ in 0..50 {
                    if dropped.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                assert!(
                    dropped.load(std::sync::atomic::Ordering::SeqCst),
                    "the pull and its body went with the reader"
                );
            })
            .await;
    }

    /// A reader that fails at once with the guest's error.
    struct GuestFailure(Option<PluginError>);

    impl tokio::io::AsyncRead for GuestFailure {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(match self.0.take() {
                Some(err) => Err(std::io::Error::other(err)),
                None => Ok(()),
            })
        }
    }

    /// The guest error a host read of `body` (served over RPC) fails with.
    async fn host_read_error(body: FetchBody) -> PluginError {
        let remote = FetchBody(BodyInner::Remote(body.into_byte_source()));
        let mut reader = remote.open().await.unwrap();
        let mut out = Vec::new();
        let err = reader.read_to_end(&mut out).await.unwrap_err();
        *err.into_inner()
            .expect("an error with a source")
            .downcast::<PluginError>()
            .expect("the guest's error")
    }

    /// The guest's own error, from the opener or from the reader, reaches
    /// the host with its code and details, so a throttle keeps its retry
    /// delay and a refresh kept elsewhere still names the keeper.
    #[tokio::test]
    async fn guest_errors_reach_the_host_with_their_code() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let wait = std::time::Duration::from_secs(30);
                let err = host_read_error(FetchBody::lazy(move || async move {
                    Ok(Box::pin(GuestFailure(Some(PluginError::rate_limited(
                        "store throttled",
                        Some(wait),
                    )))) as FetchReader)
                }))
                .await;
                assert_eq!(err.code, crate::PluginErrorCode::RateLimited, "{err}");
                assert_eq!(err.retry_after(), Some(wait));

                let err = host_read_error(FetchBody::lazy(|| async {
                    Err::<FetchReader, _>(PluginError::refresh_kept_elsewhere("expired"))
                }))
                .await;
                assert!(err.is_refresh_kept_elsewhere(), "{err}");
            })
            .await;
    }

    #[tokio::test]
    async fn an_opener_error_reaches_the_reader_as_an_error() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let body = FetchBody::lazy(|| async {
                    Err::<FetchReader, _>(PluginError::unavailable("store hung up"))
                });
                let remote = FetchBody(BodyInner::Remote(body.into_byte_source()));
                let mut reader = remote.open().await.unwrap();
                let mut out = Vec::new();
                let err = reader.read_to_end(&mut out).await.unwrap_err();
                assert!(err.to_string().contains("store hung up"), "{err}");
            })
            .await;
    }

    #[test]
    fn a_reply_round_trips_without_bodies() {
        let fetch = PlainFetch {
            media_kind: MediaKind::Audio,
            files: vec![FetchedStream {
                key: "part-001".into(),
                role: FetchedFileRole::Part,
                content_type: Some("audio/mpeg".into()),
                title: Some("Part 1".into()),
                duration_ms: Some(60_000),
                size: Some(1234),
                start_offset: 100,
                body: FetchBody::default(),
                validator: Some("\"etag\"".into()),
            }],
            chapters: vec![ChapterMarker {
                title: "One".into(),
                start_ms: 0,
            }],
            pdf_url: Some("https://example.com/a.pdf".into()),
            refreshed_credentials: Some(vec![1, 2]),
            chapter_kind: ChapterKind::Chapters,
            lead_in_cut_ms: 4_025,
            tail_cut_ms: 5_000,
        };
        let bytes = crate::media::encode_plain_fetch_bytes(fetch).unwrap();
        let back = crate::media::decode_plain_fetch_bytes(&bytes).unwrap();
        assert_eq!(back.media_kind, MediaKind::Audio);
        let file = &back.files[0];
        assert_eq!(file.key, "part-001");
        assert_eq!(file.role, FetchedFileRole::Part);
        assert_eq!(file.content_type.as_deref(), Some("audio/mpeg"));
        assert_eq!(file.title.as_deref(), Some("Part 1"));
        assert_eq!(file.duration_ms, Some(60_000));
        assert_eq!(file.size, Some(1234));
        assert_eq!(file.start_offset, 100);
        assert_eq!(file.validator.as_deref(), Some("\"etag\""));
        assert_eq!(back.chapters.len(), 1);
        assert_eq!(back.pdf_url.as_deref(), Some("https://example.com/a.pdf"));
        assert_eq!(back.refreshed_credentials, Some(vec![1, 2]));
        assert_eq!(back.chapter_kind, ChapterKind::Chapters);
        assert_eq!((back.lead_in_cut_ms, back.tail_cut_ms), (4_025, 5_000));
    }
}
