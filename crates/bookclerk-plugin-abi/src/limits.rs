//! Scalar and stream window limits for the plugin ABI.
//!
//! Every value aliases the constant declared in `schema/plugin.capnp` (via the
//! generated [`crate::plugin_capnp`] module), so the schema is the single
//! source of truth and Rust cannot drift from it.

/// Product ABI version (`apiVersion` / `plugin.toml` `api_version`).
pub const PRODUCT_API_VERSION: u32 = crate::plugin_capnp::API_VERSION;

/// Maximum decoded size of a domain-event scalar payload (not a stream).
pub const MAX_EVENT_PAYLOAD_BYTES: u32 = crate::plugin_capnp::MAX_EVENT_PAYLOAD_BYTES;

/// Maximum decoded size of an ordinary RPC scalar value (not a stream window).
pub const MAX_SCALAR_BYTES: u32 = crate::plugin_capnp::MAX_SCALAR_BYTES;

/// Most titles, and separately most removed product ids, in one
/// `ContentSource.scan` page.
pub const MAX_SCAN_PAGE_BOOKS: u32 = crate::plugin_capnp::MAX_SCAN_PAGE_BOOKS;

/// Longest scan cursor or sync token in bytes.
pub const MAX_SCAN_CURSOR_BYTES: u32 = crate::plugin_capnp::MAX_SCAN_CURSOR_BYTES;

/// Longest refreshed credential blob a storefront may hand back in bytes
/// (`ScanPage.refreshedCredentials`, `PlainFetch.refreshedCredentials`).
pub const MAX_REFRESHED_CREDENTIAL_BYTES: u32 = crate::plugin_capnp::MAX_REFRESHED_CREDENTIAL_BYTES;

/// Longest `EventPublisher.read` cursor in bytes.
pub const MAX_EVENT_CURSOR_BYTES: u32 = crate::plugin_capnp::MAX_EVENT_CURSOR_BYTES;

/// Largest `KvNamespace` value in bytes (a `[[kv_namespaces]]` row may lower
/// its own cap but never raise it past this).
pub const MAX_KV_VALUE_BYTES: u32 = crate::plugin_capnp::MAX_KV_VALUE_BYTES;

/// Longest `KvNamespace` key in UTF-8 bytes.
pub const MAX_KV_KEY_BYTES: u32 = crate::plugin_capnp::MAX_KV_KEY_BYTES;

/// Largest WebSocket message `Sockets.send` accepts or
/// `SocketHandler.message` delivers, in bytes.
pub const MAX_SOCKET_FRAME_BYTES: u32 = crate::plugin_capnp::MAX_SOCKET_FRAME_BYTES;

/// Largest per-socket attachment the host keeps, in bytes.
pub const MAX_SOCKET_ATTACHMENT_BYTES: u32 = crate::plugin_capnp::MAX_SOCKET_ATTACHMENT_BYTES;

/// Most host-brokered sockets one plugin instance may hold open at once.
pub const MAX_SOCKETS_PER_INSTANCE: u32 = crate::plugin_capnp::MAX_SOCKETS_PER_INSTANCE;

/// Most sockets into the library (accepted `Origin.connect` upgrades) one
/// relay ingress instance may hold, apart from [`MAX_SOCKETS_PER_INSTANCE`].
pub const MAX_ORIGIN_SOCKETS_PER_INSTANCE: u32 =
    crate::plugin_capnp::MAX_ORIGIN_SOCKETS_PER_INSTANCE;

/// Most heartbeat pairs one `Sockets.connect` may declare.
pub const MAX_SOCKET_AUTO_RESPONSES: u32 = crate::plugin_capnp::MAX_SOCKET_AUTO_RESPONSES;

/// Largest heartbeat request or response frame, in bytes.
pub const MAX_SOCKET_AUTO_RESPONSE_BYTES: u32 = crate::plugin_capnp::MAX_SOCKET_AUTO_RESPONSE_BYTES;

/// Shortest [`crate::SocketHeartbeat::interval_ms`], in milliseconds.
pub const MIN_SOCKET_HEARTBEAT_MS: u32 = crate::plugin_capnp::MIN_SOCKET_HEARTBEAT_MS;

/// Longest [`crate::SocketHeartbeat::interval_ms`], in milliseconds.
pub const MAX_SOCKET_HEARTBEAT_MS: u32 = crate::plugin_capnp::MAX_SOCKET_HEARTBEAT_MS;

/// Most matchers in [`crate::SocketHeartbeat::acks`], and separately in
/// [`crate::SocketHeartbeat::requests`].
pub const MAX_SOCKET_HEARTBEAT_MATCHES: u32 = crate::plugin_capnp::MAX_SOCKET_HEARTBEAT_MATCHES;

/// Largest [`crate::WebhookResponse::body`], in bytes.
pub const MAX_WEBHOOK_RESPONSE_BYTES: u32 = crate::plugin_capnp::MAX_WEBHOOK_RESPONSE_BYTES;

/// Longest a `[[webhooks]]` row may give its plugin to answer a request, in
/// milliseconds.
pub const MAX_WEBHOOK_RESPONSE_MS: u32 = crate::plugin_capnp::MAX_WEBHOOK_RESPONSE_MS;

/// Most trust anchors one `tls://` `Sockets.connect` may supply.
pub const MAX_SOCKET_TRUST_ANCHORS: u32 = crate::plugin_capnp::MAX_SOCKET_TRUST_ANCHORS;

/// Largest DER certificate a `tls://` `Sockets.connect` may supply as a trust
/// anchor, in bytes.
pub const MAX_SOCKET_TRUST_ANCHOR_BYTES: u32 = crate::plugin_capnp::MAX_SOCKET_TRUST_ANCHOR_BYTES;

/// Longest server name a `tls://` `Sockets.connect` may send as SNI, in bytes
/// (a DNS name's limit).
pub const MAX_SOCKET_SERVER_NAME_BYTES: u32 = crate::plugin_capnp::MAX_SOCKET_SERVER_NAME_BYTES;

/// Longest `Sockets.connect` URL, in bytes.
pub const MAX_SOCKET_URL_BYTES: u32 = crate::plugin_capnp::MAX_SOCKET_URL_BYTES;

/// Most request headers, and separately subprotocols, on one
/// `Sockets.connect`.
pub const MAX_SOCKET_HEADERS: u32 = crate::plugin_capnp::MAX_SOCKET_HEADERS;

/// Most header fields on one `Origin.fetch` request, and separately on its
/// response.
pub const MAX_ORIGIN_HEADERS: u32 = crate::plugin_capnp::MAX_ORIGIN_HEADERS;

/// Largest total UTF-8 bytes of header names and values on one
/// `Origin.fetch` request, and separately on its response.
pub const MAX_ORIGIN_HEADER_BYTES: u32 = crate::plugin_capnp::MAX_ORIGIN_HEADER_BYTES;

/// Longest `OriginRequest.target` (path and query), in bytes.
pub const MAX_ORIGIN_TARGET_BYTES: u32 = crate::plugin_capnp::MAX_ORIGIN_TARGET_BYTES;

/// Longest host name in `IngressStarted.origin`, in bytes.
pub const MAX_INGRESS_ORIGIN_BYTES: u32 = crate::plugin_capnp::MAX_INGRESS_ORIGIN_BYTES;

/// Largest body of an [`crate::OriginRefusal`]: the library's answer to a
/// WebSocket upgrade it did not accept. A longer body is cut to this.
pub const MAX_ORIGIN_REFUSAL_BODY_BYTES: u32 = crate::plugin_capnp::MAX_ORIGIN_REFUSAL_BODY_BYTES;

/// Most deliveries one `Webhooks.pull` returns.
pub const MAX_WEBHOOK_PULL_BATCH: u32 = crate::plugin_capnp::MAX_WEBHOOK_PULL_BATCH;

/// Longest `WebhookDelivery.leaseId`, in bytes.
pub const MAX_WEBHOOK_LEASE_ID_BYTES: u32 = crate::plugin_capnp::MAX_WEBHOOK_LEASE_ID_BYTES;

/// Longest `Webhooks.pull` visibility timeout, in milliseconds (12 hours).
pub const MAX_WEBHOOK_VISIBILITY_MS: u32 = crate::plugin_capnp::MAX_WEBHOOK_VISIBILITY_MS;

/// Largest stored webhook request body, in bytes (1 MiB).
pub const MAX_WEBHOOK_BODY_BYTES: u32 = crate::plugin_capnp::MAX_WEBHOOK_BODY_BYTES;

/// Longest `SignInOffer.path`, in bytes.
pub const MAX_SIGN_IN_PATH_BYTES: u32 = crate::plugin_capnp::MAX_SIGN_IN_PATH_BYTES;

/// Longest `SignInRequest.target` (path and query), in bytes.
pub const MAX_SIGN_IN_TARGET_BYTES: u32 = crate::plugin_capnp::MAX_SIGN_IN_TARGET_BYTES;

/// Most header fields on one sign-in request, and separately its answer.
pub const MAX_SIGN_IN_HEADERS: u32 = crate::plugin_capnp::MAX_SIGN_IN_HEADERS;

/// Largest total header bytes on one sign-in request, and separately its answer.
pub const MAX_SIGN_IN_HEADER_BYTES: u32 = crate::plugin_capnp::MAX_SIGN_IN_HEADER_BYTES;

/// Largest `SignInRequest.body` the host forwards, in bytes (1 MiB).
pub const MAX_SIGN_IN_REQUEST_BODY_BYTES: u32 = crate::plugin_capnp::MAX_SIGN_IN_REQUEST_BODY_BYTES;

/// Largest `SignInResponse.body` the host serves, in bytes (8 MiB).
pub const MAX_SIGN_IN_RESPONSE_BODY_BYTES: u32 =
    crate::plugin_capnp::MAX_SIGN_IN_RESPONSE_BODY_BYTES;

/// Most fields on one `SignInForm`.
pub const MAX_SIGN_IN_FORM_FIELDS: u32 = crate::plugin_capnp::MAX_SIGN_IN_FORM_FIELDS;

/// Most options on one `SignInField`.
pub const MAX_SIGN_IN_FIELD_OPTIONS: u32 = crate::plugin_capnp::MAX_SIGN_IN_FIELD_OPTIONS;

/// Longest text on one `SignInForm`, in bytes.
pub const MAX_SIGN_IN_FORM_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_SIGN_IN_FORM_TEXT_BYTES;

/// Most request headers a `[[webhooks]]` row keeps.
pub const MAX_WEBHOOK_HEADERS: u32 = crate::plugin_capnp::MAX_WEBHOOK_HEADERS;

/// Longest `[[webhooks]]` name, in bytes.
pub const MAX_WEBHOOK_NAME_BYTES: u32 = crate::plugin_capnp::MAX_WEBHOOK_NAME_BYTES;

/// Longest kept request header value, in bytes.
pub const MAX_WEBHOOK_HEADER_VALUE_BYTES: u32 = crate::plugin_capnp::MAX_WEBHOOK_HEADER_VALUE_BYTES;

/// Longest [`crate::ProvisionGrant`] token, in bytes.
pub const MAX_PROVISION_TOKEN_BYTES: u32 = crate::plugin_capnp::MAX_PROVISION_TOKEN_BYTES;

/// Longest [`crate::ProvisionedSecret`] value, in bytes.
pub const MAX_PROVISION_SECRET_BYTES: u32 = crate::plugin_capnp::MAX_PROVISION_SECRET_BYTES;

/// Most credentials one [`crate::Provisioned`] returns.
pub const MAX_PROVISION_SECRETS: u32 = crate::plugin_capnp::MAX_PROVISION_SECRETS;

/// Largest provisioning settings or inputs JSON text, in bytes.
pub const MAX_PROVISION_SETTINGS_BYTES: u32 = crate::plugin_capnp::MAX_PROVISION_SETTINGS_BYTES;

/// Most lines in [`crate::Provisioned::summary`].
pub const MAX_PROVISION_SUMMARY_LINES: u32 = crate::plugin_capnp::MAX_PROVISION_SUMMARY_LINES;

/// Longest line of [`crate::Provisioned::summary`], in bytes.
pub const MAX_PROVISION_SUMMARY_LINE_BYTES: u32 =
    crate::plugin_capnp::MAX_PROVISION_SUMMARY_LINE_BYTES;
/// Most URLs in one `MediaDownloader.downloadMedia` call.
pub const MAX_DOWNLOAD_URLS: u32 = crate::plugin_capnp::MAX_DOWNLOAD_URLS;

/// Largest image body one `MediaDownloader.downloadMedia` URL may return
/// (`media = image`).
pub const MAX_IMAGE_BYTES: u32 = crate::plugin_capnp::MAX_IMAGE_BYTES;

/// Largest audio body one `MediaDownloader.downloadMedia` URL may return
/// (`media = audio`): a storefront's sample.
pub const MAX_AUDIO_BYTES: u32 = crate::plugin_capnp::MAX_AUDIO_BYTES;

/// Largest body one `MediaDownloader.downloadMedia` URL of `media` may return:
/// [`MAX_IMAGE_BYTES`] for images, [`MAX_AUDIO_BYTES`] for audio.
#[must_use]
pub const fn max_download_bytes(media: crate::RemoteMedia) -> u32 {
    match media {
        crate::RemoteMedia::Image => MAX_IMAGE_BYTES,
        crate::RemoteMedia::Audio => MAX_AUDIO_BYTES,
    }
}

/// Longest cache header value one `MediaDownloader.downloadMedia` call carries in
/// either direction, in bytes.
pub const MAX_DOWNLOAD_HEADER_BYTES: u32 = crate::plugin_capnp::MAX_DOWNLOAD_HEADER_BYTES;

/// Largest metadata file `MetadataFiles.parse` reads and `MetadataFiles.render`
/// returns, in bytes.
pub const MAX_METADATA_FILE_BYTES: u32 = crate::plugin_capnp::MAX_METADATA_FILE_BYTES;

/// Longest description a `MetadataFileRecord` carries, in UTF-8 bytes.
pub const MAX_METADATA_FILE_DESCRIPTION_BYTES: u32 =
    crate::plugin_capnp::MAX_METADATA_FILE_DESCRIPTION_BYTES;

/// Longest other text value in a `MetadataFileRecord`, in UTF-8 bytes.
pub const MAX_METADATA_FILE_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_METADATA_FILE_TEXT_BYTES;

/// Most entries in each non-chapter list of a `MetadataFileRecord`.
pub const MAX_METADATA_FILE_LIST_ENTRIES: u32 = crate::plugin_capnp::MAX_METADATA_FILE_LIST_ENTRIES;

/// Most chapters in a `MetadataFileRecord`.
pub const MAX_METADATA_FILE_CHAPTERS: u32 = crate::plugin_capnp::MAX_METADATA_FILE_CHAPTERS;

/// Most audio files a `MetadataFiles.render` request names.
pub const MAX_METADATA_AUDIO_FILES: u32 = crate::plugin_capnp::MAX_METADATA_AUDIO_FILES;

/// Longest notification title or field name, in UTF-8 bytes.
pub const MAX_NOTIFICATION_TITLE_BYTES: u32 = crate::plugin_capnp::MAX_NOTIFICATION_TITLE_BYTES;

/// Longest notification plain-text or markdown body, in UTF-8 bytes.
pub const MAX_NOTIFICATION_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_NOTIFICATION_TEXT_BYTES;

/// Longest notification HTML body, in UTF-8 bytes.
pub const MAX_NOTIFICATION_HTML_BYTES: u32 = crate::plugin_capnp::MAX_NOTIFICATION_HTML_BYTES;

/// Most labelled fields on one notification message or raise.
pub const MAX_NOTIFICATION_FIELDS: u32 = crate::plugin_capnp::MAX_NOTIFICATION_FIELDS;

/// Longest notification field value, link, group key or alert key, in UTF-8
/// bytes.
pub const MAX_NOTIFICATION_FIELD_BYTES: u32 = crate::plugin_capnp::MAX_NOTIFICATION_FIELD_BYTES;

/// Longest notifier destination address document, in UTF-8 bytes.
pub const MAX_NOTIFIER_ADDRESS_BYTES: u32 = crate::plugin_capnp::MAX_NOTIFIER_ADDRESS_BYTES;

/// Largest `MessageThemeLogo.png`, in bytes.
pub const MAX_MESSAGE_THEME_LOGO_BYTES: u32 = crate::plugin_capnp::MAX_MESSAGE_THEME_LOGO_BYTES;

/// Most recipients one `Notifier.send` answers, and most recipient keys
/// [`crate::NotifySendParams::recipients`] names.
pub const MAX_NOTIFY_RECIPIENTS: u32 = crate::plugin_capnp::MAX_NOTIFY_RECIPIENTS;

/// Longest recipient key, in bytes.
pub const MAX_NOTIFY_RECIPIENT_KEY_BYTES: u32 = crate::plugin_capnp::MAX_NOTIFY_RECIPIENT_KEY_BYTES;

/// Longest diagnostic code (`550 5.1.1`) of a recipient or a delivery
/// report, in bytes.
pub const MAX_NOTIFY_CODE_BYTES: u32 = crate::plugin_capnp::MAX_NOTIFY_CODE_BYTES;

/// Most reports one `NotificationRaiser.report` takes.
pub const MAX_NOTIFY_REPORTS: u32 = crate::plugin_capnp::MAX_NOTIFY_REPORTS;

/// Largest observability batch body the host sends, in bytes.
pub const MAX_OBSERVABILITY_BATCH_BYTES: u32 = crate::plugin_capnp::MAX_OBSERVABILITY_BATCH_BYTES;

/// Longest one observability destination handler call may run, in
/// milliseconds.
pub const OBSERVABILITY_CALL_DEADLINE_MS: u32 = crate::plugin_capnp::OBSERVABILITY_CALL_DEADLINE_MS;

/// Longest message in an observability outcome, in UTF-8 bytes.
pub const MAX_OBSERVABILITY_MESSAGE_BYTES: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_MESSAGE_BYTES;

/// Longest wait an observability retry may ask for, in milliseconds.
pub const MAX_OBSERVABILITY_RETRY_AFTER_MS: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_RETRY_AFTER_MS;

/// Largest observability query SQL text, in UTF-8 bytes.
pub const MAX_OBSERVABILITY_QUERY_SQL_BYTES: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_QUERY_SQL_BYTES;

/// Most rows one observability query answer carries.
pub const MAX_OBSERVABILITY_QUERY_ROWS: u32 = crate::plugin_capnp::MAX_OBSERVABILITY_QUERY_ROWS;

/// Largest JSON rows body of one observability query answer, in bytes.
pub const MAX_OBSERVABILITY_QUERY_REPLY_BYTES: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_QUERY_REPLY_BYTES;

/// Most columns one observability query answer carries.
pub const MAX_OBSERVABILITY_QUERY_COLUMNS: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_QUERY_COLUMNS;

/// Largest Parquet payload of one `hotRows` answer, in bytes.
pub const MAX_OBSERVABILITY_HOT_ROWS_BYTES: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_HOT_ROWS_BYTES;

/// Most in-flight file keys one `hotRows` answer names.
pub const MAX_OBSERVABILITY_HOT_SKIP_KEYS: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_HOT_SKIP_KEYS;

/// Most `extraRows` entries one observability query carries.
pub const MAX_OBSERVABILITY_QUERY_EXTRA_TABLES: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_QUERY_EXTRA_TABLES;

/// Most `skipKeys` one observability query carries.
pub const MAX_OBSERVABILITY_QUERY_SKIP_KEYS: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_QUERY_SKIP_KEYS;

/// Most `pagedOutKeys` one observability query carries, and most
/// `omittedKeys` its answer names.
pub const MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS: u32 =
    crate::plugin_capnp::MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS;

/// Most checks one notifier deliverability report lists.
pub const MAX_DELIVERABILITY_CHECKS: u32 = crate::plugin_capnp::MAX_DELIVERABILITY_CHECKS;

/// Most genre label paths one title record carries; the host keeps the first
/// this many.
pub const MAX_GENRE_LABELS: u32 = crate::plugin_capnp::MAX_GENRE_LABELS;

/// Most pieces one genre label path holds; the host keeps the broadest this
/// many.
pub const MAX_GENRE_LABEL_PIECES: u32 = crate::plugin_capnp::MAX_GENRE_LABEL_PIECES;

/// Longest genre label piece name or source id, in UTF-8 bytes; the host
/// drops a longer piece.
pub const MAX_GENRE_LABEL_PIECE_BYTES: u32 = crate::plugin_capnp::MAX_GENRE_LABEL_PIECE_BYTES;

/// Most pieces of advice one notifier deliverability report lists.
pub const MAX_DELIVERABILITY_ADVICE: u32 = crate::plugin_capnp::MAX_DELIVERABILITY_ADVICE;

/// Longest a notifier's deliverability check may run, in milliseconds.
pub const DELIVERABILITY_CHECK_DEADLINE_MS: u32 =
    crate::plugin_capnp::DELIVERABILITY_CHECK_DEADLINE_MS;

/// Longest model name on the `AI` binding (`@<plugin id>/<model id>`), in
/// UTF-8 bytes.
pub const MAX_AI_MODEL_NAME_BYTES: u32 = crate::plugin_capnp::MAX_AI_MODEL_NAME_BYTES;

/// Most models one plugin lists on its `ai` entrypoint.
pub const MAX_AI_MODELS: u32 = crate::plugin_capnp::MAX_AI_MODELS;

/// Most texts in one text-embedding run.
pub const MAX_AI_EMBED_TEXTS: u32 = crate::plugin_capnp::MAX_AI_EMBED_TEXTS;

/// Longest text in a text-embedding run, in UTF-8 bytes.
pub const MAX_AI_EMBED_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_AI_EMBED_TEXT_BYTES;

/// Most numbers in one embedding vector.
pub const MAX_AI_EMBED_DIMENSIONS: u32 = crate::plugin_capnp::MAX_AI_EMBED_DIMENSIONS;

/// Most language tags on one listed model.
pub const MAX_AI_LANGUAGES: u32 = crate::plugin_capnp::MAX_AI_LANGUAGES;

/// Samples per second of the audio in a speech-to-text run: one channel
/// of signed 16-bit little-endian samples.
pub const AI_SPEECH_SAMPLE_RATE_HZ: u32 = crate::plugin_capnp::AI_SPEECH_SAMPLE_RATE_HZ;

/// Longest audio in one speech-to-text run, in bytes: 60 seconds.
pub const MAX_AI_SPEECH_AUDIO_BYTES: u32 = crate::plugin_capnp::MAX_AI_SPEECH_AUDIO_BYTES;

/// Most hints in one speech-to-text run.
pub const MAX_AI_SPEECH_HINTS: u32 = crate::plugin_capnp::MAX_AI_SPEECH_HINTS;

/// Longest hint in a speech-to-text run, in UTF-8 bytes.
pub const MAX_AI_SPEECH_HINT_BYTES: u32 = crate::plugin_capnp::MAX_AI_SPEECH_HINT_BYTES;

/// Longest text of one speech-to-text reply, in UTF-8 bytes.
pub const MAX_AI_SPEECH_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_AI_SPEECH_TEXT_BYTES;

/// Most words in one speech-to-text reply.
pub const MAX_AI_SPEECH_WORDS: u32 = crate::plugin_capnp::MAX_AI_SPEECH_WORDS;

/// Longest word in a speech-to-text reply, in UTF-8 bytes.
pub const MAX_AI_SPEECH_WORD_BYTES: u32 = crate::plugin_capnp::MAX_AI_SPEECH_WORD_BYTES;

/// Most calls to the `ACTIVITY` binding in one minute, for one plugin.
pub const ACTIVITY_CALLS_PER_MINUTE: u32 = crate::plugin_capnp::ACTIVITY_CALLS_PER_MINUTE;

/// Most calls to the `LIBRARY` binding in one minute, for one plugin.
pub const LIBRARY_CALLS_PER_MINUTE: u32 = crate::plugin_capnp::LIBRARY_CALLS_PER_MINUTE;

/// Most calls to the `DISCOVER` binding in one minute, for one plugin.
pub const DISCOVER_CALLS_PER_MINUTE: u32 = crate::plugin_capnp::DISCOVER_CALLS_PER_MINUTE;

/// Most books on one page of the `DISCOVER` binding.
pub const MAX_STORE_BOOK_PAGE: u32 = crate::plugin_capnp::MAX_STORE_BOOK_PAGE;

/// Most books one `matches` call of the `DISCOVER` binding asks about.
pub const MAX_MATCH_BOOKS: u32 = crate::plugin_capnp::MAX_MATCH_BOOKS;

/// Most books one `matches` call asks about with offers.
pub const MAX_OFFER_BOOKS: u32 = crate::plugin_capnp::MAX_OFFER_BOOKS;

/// Most UTF-8 bytes the text of all books of one `matches` call takes.
pub const MAX_MATCH_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_MATCH_TEXT_BYTES;

/// Longest text of a search on the `LIBRARY` and `DISCOVER` bindings, in
/// UTF-8 bytes.
pub const MAX_SEARCH_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_SEARCH_TEXT_BYTES;

/// Most audio files in one [`crate::FingerprintedCopy`].
pub const MAX_FINGERPRINT_FILES: u32 = crate::plugin_capnp::MAX_FINGERPRINT_FILES;

/// Most bytes one read of a fingerprint on the `LIBRARY` binding answers.
pub const MAX_FINGERPRINT_READ_BYTES: u32 = crate::plugin_capnp::MAX_FINGERPRINT_READ_BYTES;

/// Most calls to the `PATRONS` binding in one minute, for one plugin.
pub const PATRON_CALLS_PER_MINUTE: u32 = crate::plugin_capnp::PATRON_CALLS_PER_MINUTE;

/// Most entries on one page of the `ACTIVITY` or `PATRONS` binding.
pub const MAX_ACTIVITY_PAGE: u32 = crate::plugin_capnp::MAX_ACTIVITY_PAGE;

/// Longest cursor of the `ACTIVITY` and `PATRONS` bindings, in UTF-8 bytes.
pub const MAX_ACTIVITY_CURSOR_BYTES: u32 = crate::plugin_capnp::MAX_ACTIVITY_CURSOR_BYTES;

/// Longest id of a book, series or person on the `ACTIVITY` binding, in
/// UTF-8 bytes.
pub const MAX_ACTIVITY_ID_BYTES: u32 = crate::plugin_capnp::MAX_ACTIVITY_ID_BYTES;

/// Longest title or list of authors on a wish, in UTF-8 bytes.
pub const MAX_WISH_TEXT_BYTES: u32 = crate::plugin_capnp::MAX_WISH_TEXT_BYTES;

/// Longest id of an outside account on the `PATRONS` binding, in UTF-8
/// bytes.
pub const MAX_PATRON_EXTERNAL_ID_BYTES: u32 = crate::plugin_capnp::MAX_PATRON_EXTERNAL_ID_BYTES;

/// Longest label of an outside account on the `PATRONS` binding, in UTF-8
/// bytes.
pub const MAX_PATRON_LINK_LABEL_BYTES: u32 = crate::plugin_capnp::MAX_PATRON_LINK_LABEL_BYTES;

/// Characters of a link code, in Crockford's base 32 and without the hyphen
/// the web app shows in the middle.
pub const LINK_CODE_CHARS: u32 = crate::plugin_capnp::LINK_CODE_CHARS;

/// How long a link code works, in milliseconds.
pub const LINK_CODE_LIFETIME_MS: u32 = crate::plugin_capnp::LINK_CODE_LIFETIME_MS;

/// Parses a `MediaDownloader.downloadMedia` sink key into the URL index it names.
///
/// The guest puts the body for `urls[i]` under the key `i`. Only the
/// canonical decimal spelling is accepted (`0`, `7`, `31`; never `07`, `+7`,
/// ` 7` or `7.0`), so each index has exactly one key.
///
/// # Arguments
///
/// * `key` - The key the guest wrote under (untrusted).
/// * `slots` - Number of URLs in the request; valid indexes are `0..slots`.
///
/// # Returns
///
/// The index, or `None` when `key` is not a canonical index below `slots`.
#[must_use]
pub fn download_sink_slot(key: &str, slots: usize) -> Option<usize> {
    let canonical = !key.is_empty()
        && key.len() <= 20
        && key.bytes().all(|b| b.is_ascii_digit())
        && (key == "0" || !key.starts_with('0'));
    if !canonical {
        return None;
    }
    key.parse::<usize>().ok().filter(|index| *index < slots)
}

/// Longest `[triggers] crons` source in bytes (`ScheduledController.cron`).
pub const MAX_CRON_BYTES: u32 = crate::plugin_capnp::MAX_CRON_BYTES;

/// Largest `KvNamespace` metadata JSON text in bytes.
pub const MAX_KV_METADATA_BYTES: u32 = crate::plugin_capnp::MAX_KV_METADATA_BYTES;

/// Maximum bytes returned by one `ByteSource.pull` (flow-control window).
pub const MAX_STREAM_WINDOW_BYTES: u32 = crate::plugin_capnp::MAX_STREAM_WINDOW_BYTES;

/// Maximum objects in one `Destination.list` page.
pub const MAX_LIST_PAGE: u32 = crate::plugin_capnp::MAX_LIST_PAGE;

/// Maximum already-separated operations in one plugin-owned migration.
pub const MAX_PLUGIN_MIGRATION_OPS: u32 = crate::plugin_capnp::MAX_PLUGIN_MIGRATION_OPS;

/// Maximum already-separated operations across one `databaseMigrations`
/// registration (independent of the per-migration cap and of id+SQL UTF-8 bytes).
pub const MAX_PLUGIN_MIGRATION_TOTAL_OPS: u32 = crate::plugin_capnp::MAX_PLUGIN_MIGRATION_TOTAL_OPS;

/// Maximum aggregate UTF-8 bytes of plugin migration ids plus SQL in one
/// `databaseMigrations` registration (Cap'n Proto framing is not counted).
pub const MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES: u32 =
    crate::plugin_capnp::MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES;

/// Negotiated numeric limits advertised at [`super::PluginDescribe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScalarLimits {
    /// [`MAX_SCALAR_BYTES`] (or a host-clamped lower value).
    pub max_scalar_bytes: u32,
    /// [`MAX_STREAM_WINDOW_BYTES`] (or a host-clamped lower value).
    pub max_stream_window_bytes: u32,
    /// [`MAX_LIST_PAGE`] (or a host-clamped lower value).
    pub max_list_page: u32,
}

impl Default for ScalarLimits {
    fn default() -> Self {
        Self {
            max_scalar_bytes: MAX_SCALAR_BYTES,
            max_stream_window_bytes: MAX_STREAM_WINDOW_BYTES,
            max_list_page: MAX_LIST_PAGE,
        }
    }
}

impl ScalarLimits {
    /// Rejects zero or above-product-maxima limits.
    ///
    /// # Errors
    ///
    /// Returns [`crate::PluginError::invalid_params`] when any component is
    /// zero or larger than the product constant.
    pub fn validate(self) -> crate::Result<Self> {
        if self.max_scalar_bytes == 0
            || self.max_stream_window_bytes == 0
            || self.max_list_page == 0
        {
            return Err(crate::PluginError::invalid_params(
                "scalar limits must be non-zero",
            ));
        }
        if self.max_scalar_bytes > MAX_SCALAR_BYTES
            || self.max_stream_window_bytes > MAX_STREAM_WINDOW_BYTES
            || self.max_list_page > MAX_LIST_PAGE
        {
            return Err(crate::PluginError::invalid_params(
                "scalar limits exceed product maxima",
            ));
        }
        Ok(self)
    }

    /// Intersection of host-offered and guest-accepted limits (component-wise min).
    #[must_use]
    pub fn intersect(self, other: Self) -> Self {
        Self {
            max_scalar_bytes: self.max_scalar_bytes.min(other.max_scalar_bytes),
            max_stream_window_bytes: self
                .max_stream_window_bytes
                .min(other.max_stream_window_bytes),
            max_list_page: self.max_list_page.min(other.max_list_page).max(1),
        }
    }

    /// Clamps a list page `limit` into `(0, max_list_page]`.
    #[must_use]
    pub fn clamp_list_limit(self, limit: u32) -> u32 {
        let requested = if limit == 0 {
            self.max_list_page
        } else {
            limit
        };
        requested.min(self.max_list_page).max(1)
    }
}

/// Most files in one `fetchTitle` reply (`PlainFetch.files`).
pub const MAX_FETCHED_FILES: u32 = crate::plugin_capnp::MAX_FETCHED_FILES;

/// Longest fetched-file key (`FetchedStream.key`, `FetchResume.key`), in bytes.
pub const MAX_FETCH_KEY_BYTES: u32 = crate::plugin_capnp::MAX_FETCH_KEY_BYTES;

/// Longest fetched-file validator (`FetchedStream.validator`), in bytes.
pub const MAX_FETCH_VALIDATOR_BYTES: u32 = crate::plugin_capnp::MAX_FETCH_VALIDATOR_BYTES;

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn intersect_takes_minima() {
        let host = ScalarLimits::default();
        let guest = ScalarLimits {
            max_scalar_bytes: 64 * 1024,
            max_stream_window_bytes: 32 * 1024,
            max_list_page: 10,
        };
        let out = host.intersect(guest);
        assert_eq!(out.max_scalar_bytes, 64 * 1024);
        assert_eq!(out.max_stream_window_bytes, 32 * 1024);
        assert_eq!(out.max_list_page, 10);
    }

    #[test]
    fn clamp_list_limit_defaults_and_caps() {
        let limits = ScalarLimits::default();
        assert_eq!(limits.clamp_list_limit(0), MAX_LIST_PAGE);
        assert_eq!(limits.clamp_list_limit(1), 1);
        assert_eq!(limits.clamp_list_limit(10_000), MAX_LIST_PAGE);
    }

    #[test]
    fn each_media_has_its_own_cap() {
        assert_eq!(
            max_download_bytes(crate::RemoteMedia::Image),
            MAX_IMAGE_BYTES
        );
        assert_eq!(
            max_download_bytes(crate::RemoteMedia::Audio),
            MAX_AUDIO_BYTES
        );
        const { assert!(MAX_AUDIO_BYTES > MAX_IMAGE_BYTES) };
    }

    #[test]
    fn download_sink_slot_accepts_canonical_indexes_only() {
        assert_eq!(download_sink_slot("0", 3), Some(0));
        assert_eq!(download_sink_slot("31", 32), Some(31));
        for key in [
            "", "32", "01", "00", "+1", "-1", " 1", "1 ", "1.0", "a", "１",
        ] {
            assert_eq!(download_sink_slot(key, 32), None, "{key:?}");
        }
        assert_eq!(download_sink_slot("3", 32), Some(3));
        assert_eq!(download_sink_slot("0", 0), None);
        assert_eq!(download_sink_slot(&"9".repeat(21), usize::MAX), None);
        assert_eq!(download_sink_slot("18446744073709551616", usize::MAX), None);
    }

    #[test]
    fn validate_rejects_zero_and_oversize() {
        assert!(ScalarLimits::default().validate().is_ok());
        assert!(ScalarLimits {
            max_scalar_bytes: 0,
            ..ScalarLimits::default()
        }
        .validate()
        .is_err());
        assert!(ScalarLimits {
            max_list_page: MAX_LIST_PAGE + 1,
            ..ScalarLimits::default()
        }
        .validate()
        .is_err());
    }
}
