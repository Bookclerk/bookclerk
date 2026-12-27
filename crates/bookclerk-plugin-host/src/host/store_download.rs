//! The `store.download` span of one store download.
//!
//! Every storefront hands its files to the host as streams, so the host sees
//! each download end whichever plugin it came from. The span runs from the
//! `fetchTitle` call to the last byte of the last file, and once the files
//! are all in it carries their size and format. The observability pipeline
//! turns finished ones into the `bookclerk.download.*` metrics.
//!
//! A storefront that downloads by itself and streams the result (Audible)
//! spends most of that time before its reply; one that answers with lazy
//! bodies spends it in the bodies. Timing both together is what makes the
//! durations comparable. The span carries the plugin and fixed names only:
//! no title, account or path.

use bookclerk_plugin_abi::{FetchedFileRole, PluginError, PluginErrorCode};
use tracing::Instrument;

/// The format of an archive, which is counted as it was sent and not by what
/// is inside.
const ARCHIVE: &str = "archive";

/// The format of a download whose audio files are not all the same.
const MIXED: &str = "mixed";

/// The format of a download with no audio file in a known format.
const UNKNOWN: &str = "unknown";

/// One store download being timed. Dropping it before it ends (a cancelled
/// acquire drops the work) records it as canceled.
#[derive(Debug)]
pub(crate) struct StoreDownload {
    /// The `store.download` span; it closes with this value.
    span: tracing::Span,
    /// Whether the span already says how the download ended.
    ended: bool,
}

impl StoreDownload {
    /// Starts timing a download, under the caller's current span.
    ///
    /// # Arguments
    ///
    /// * `plugin` - The storefront's plugin key.
    pub(crate) fn begin(plugin: &str) -> Self {
        Self {
            span: tracing::info_span!(
                "store.download",
                plugin,
                format = tracing::field::Empty,
                bytes = tracing::field::Empty,
                outcome = tracing::field::Empty
            ),
            ended: false,
        }
    }

    /// The span, for the work of the download to run in.
    pub(crate) fn span(&self) -> tracing::Span {
        self.span.clone()
    }

    /// Runs the storefront's call inside the span.
    ///
    /// # Arguments
    ///
    /// * `call` - The `fetchTitle` call.
    ///
    /// # Returns
    ///
    /// The call's reply, and the download still being timed.
    ///
    /// # Errors
    ///
    /// The call's own error, which also ends the download.
    pub(crate) async fn ask<T>(
        self,
        call: impl std::future::Future<Output = Result<T, PluginError>>,
    ) -> Result<(T, Self), PluginError> {
        match call.instrument(self.span()).await {
            Ok(reply) => Ok((reply, self)),
            Err(err) => {
                self.fail(&err);
                Err(err)
            }
        }
    }

    /// Ends a download whose files are all in the host's folder.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Bytes that arrived, without those an earlier attempt
    ///   left.
    /// * `format` - The download's format, from [`download_format`].
    pub(crate) fn finish(mut self, bytes: u64, format: &'static str) {
        self.span.record("bytes", bytes);
        self.span.record("format", format);
        self.end("ok");
    }

    /// Ends a download that `err` stopped.
    pub(crate) fn fail(mut self, err: &PluginError) {
        self.end(if err.code == PluginErrorCode::Cancelled {
            "canceled"
        } else if err.code == PluginErrorCode::DeadlineExceeded {
            "exceededDeadline"
        } else {
            "exception"
        });
    }

    /// Records how the download ended.
    fn end(&mut self, outcome: &'static str) {
        self.span.record("outcome", outcome);
        self.ended = true;
    }
}

impl Drop for StoreDownload {
    fn drop(&mut self) {
        if !self.ended {
            self.end("canceled");
        }
    }
}

/// The one format a download is counted under.
///
/// # Arguments
///
/// * `files` - Each file's role and the extension the host named it with.
///   Covers, store records and companion PDFs are ignored.
///
/// # Returns
///
/// The audio files' shared extension, `archive` for archives, `mixed` when
/// they differ, and `unknown` when no file has a known one. The host picks
/// extensions from a fixed list, so the set of values is bounded.
pub(crate) fn download_format(
    files: impl IntoIterator<Item = (FetchedFileRole, Option<&'static str>)>,
) -> &'static str {
    let mut found = None;
    for (role, ext) in files {
        let format = match role {
            FetchedFileRole::Part | FetchedFileRole::Whole => ext.unwrap_or(UNKNOWN),
            FetchedFileRole::Archive => ARCHIVE,
            FetchedFileRole::Unspecified
            | FetchedFileRole::Cover
            | FetchedFileRole::CatalogRecord
            | FetchedFileRole::Annotations
            | FetchedFileRole::CompanionPdf => continue,
        };
        match found {
            None => found = Some(format),
            Some(seen) if seen == format => {}
            Some(_) => return MIXED,
        }
    }
    found.unwrap_or(UNKNOWN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    /// A writer that appends formatted log lines to a shared buffer.
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl Write for Buf {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log buf").extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The closed `store.download` spans `run` leaves, as logged fields.
    fn closed_spans(run: impl FnOnce()) -> Vec<serde_json::Value> {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
            .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
            .with_writer(move || Buf(Arc::clone(&sink)))
            .finish();
        let _default = tracing::subscriber::set_default(subscriber);
        tracing::callsite::rebuild_interest_cache();
        run();
        let text = String::from_utf8(bytes.lock().expect("log buf").clone()).expect("utf-8");
        text.lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("json"))
            .filter(|line| line["span"]["name"] == "store.download")
            .map(|line| line["span"].clone())
            .collect()
    }

    #[test]
    fn a_download_span_says_how_it_ended() {
        let spans = closed_spans(|| {
            StoreDownload::begin("libro").finish(42, "mp3");
            StoreDownload::begin("libro").fail(&PluginError::unavailable("reset"));
            StoreDownload::begin("libro").fail(&PluginError::cancelled("stop"));
            StoreDownload::begin("libro")
                .fail(&PluginError::new(PluginErrorCode::DeadlineExceeded, "late"));
            drop(StoreDownload::begin("libro"));
        });
        let outcomes: Vec<_> = spans.iter().map(|span| &span["outcome"]).collect();
        assert_eq!(
            outcomes,
            [
                "ok",
                "exception",
                "canceled",
                "exceededDeadline",
                "canceled"
            ]
        );
        assert_eq!(spans[0]["plugin"], "libro");
        assert_eq!(spans[0]["bytes"], 42);
        assert_eq!(spans[0]["format"], "mp3");
        assert!(spans[1].get("bytes").is_none(), "{}", spans[1]);
    }

    #[test]
    fn a_refused_call_ends_the_download() {
        let spans = closed_spans(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("runtime");
            runtime.block_on(async {
                let refused = async { Err::<(), _>(PluginError::unavailable("down")) };
                let err = StoreDownload::begin("libro").ask(refused).await;
                assert_eq!(err.expect_err("refused").code, PluginErrorCode::Unavailable);
                let answered = async { Ok(7) };
                let (reply, download) = StoreDownload::begin("libro")
                    .ask(answered)
                    .await
                    .expect("answered");
                assert_eq!(reply, 7);
                download.finish(1, "mp3");
            });
        });
        let outcomes: Vec<_> = spans.iter().map(|span| &span["outcome"]).collect();
        assert_eq!(outcomes, ["exception", "ok"]);
    }

    #[test]
    fn a_download_has_one_format() {
        use FetchedFileRole::{Archive, Cover, Part, Whole};
        let mp3 = Some("mp3");
        assert_eq!(
            download_format([(Part, mp3), (Part, mp3), (Cover, Some("jpg"))]),
            "mp3"
        );
        assert_eq!(download_format([(Whole, Some("m4b"))]), "m4b");
        assert_eq!(download_format([(Archive, None)]), "archive");
        assert_eq!(download_format([(Part, mp3), (Archive, None)]), "mixed");
        assert_eq!(download_format([(Part, None)]), "unknown");
        assert_eq!(download_format([(Cover, Some("jpg"))]), "unknown");
    }
}
