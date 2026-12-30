/**
 * GENERATED FILE - do not edit. Run `python3 scripts/gen-plugin-abi.py --write` after changing crates/bookclerk-plugin-abi/schema/plugin.capnp.
 *
 * TypeScript projection of the product ABI constants and enum ordinal
 * tables declared in `crates/bookclerk-plugin-abi/schema/plugin.capnp`.
 */

/** Product ABI version (`plugin.toml` `api_version` / `describe().apiVersion`). */
export const PRODUCT_API_VERSION = 3 as const;

/** Maximum decoded size of an ordinary RPC scalar value (not a stream window). */
export const MAX_SCALAR_BYTES = 262144 as const;

/** Maximum bytes returned by one `ByteSource.pull` (flow-control window). */
export const MAX_STREAM_WINDOW_BYTES = 1048576 as const;

/** Maximum objects in one `Destination.list` page. */
export const MAX_LIST_PAGE = 256 as const;

/**
 * Maximum keys or key pairs in one `Destination.moveMany`, `deleteMany` or
 * `headMany` call, and maximum outcomes in one reply.
 */
export const MAX_BATCH_KEYS = 256 as const;

/** Maximum changes in one `Destination.changes` page. */
export const MAX_CHANGES_PAGE = 256 as const;

/** Maximum bytes of a `Destination.changes` cursor. */
export const MAX_CHANGES_CURSOR_BYTES = 4096 as const;

/** Maximum job / event checkpoint payload size (bytes). */
export const MAX_CHECKPOINT_BYTES = 65536 as const;

/** Maximum titles, and separately removed product ids, in one `ScanPage`. */
export const MAX_SCAN_PAGE_BOOKS = 500 as const;

/** Maximum bytes of a scan cursor or sync token. */
export const MAX_SCAN_CURSOR_BYTES = 4096 as const;

/**
 * Maximum store product ids in one `ContentSource.readPersonalState` call,
 * changes in one `writePersonalState` call, and entries or outcomes in one
 * reply to either.
 */
export const MAX_PERSONAL_STATE_BATCH = 50 as const;

/** Maximum bytes of a patron's review title (`PersonalStateEntry.reviewTitle`). */
export const MAX_REVIEW_TITLE_BYTES = 256 as const;

/** Maximum bytes of a patron's review text (`PersonalStateEntry.reviewText`). */
export const MAX_REVIEW_TEXT_BYTES = 8192 as const;

/** Most customer reviews one `listReviews` page may carry. */
export const MAX_CUSTOMER_REVIEWS = 50 as const;

/** Longest text of one customer review, in UTF-8 bytes. */
export const MAX_CUSTOMER_REVIEW_TEXT_BYTES = 32768 as const;

/**
 * Longest id, headline, writer's name or date of one customer review, in
 * UTF-8 bytes.
 */
export const MAX_CUSTOMER_REVIEW_FIELD_BYTES = 512 as const;

/** Maximum identifiers on one `PersonalTitleRef`. */
export const MAX_PERSONAL_TITLE_IDENTIFIERS = 16 as const;

/**
 * Maximum bytes of a store's own reference for a title
 * (`PersonalStateEntry.storeRef`, `PersonalTitleRef.storeRef`).
 */
export const MAX_PERSONAL_STORE_REF_BYTES = 256 as const;

/** Maximum titles on one page of `ContentSource.listWantedTitles`. */
export const MAX_WANTED_TITLES = 50 as const;

/** Maximum bytes of a wanted title's name, and of its cover URL. */
export const MAX_WANTED_TITLE_BYTES = 2048 as const;

/** Maximum authors on one `WantedTitle`. */
export const MAX_WANTED_TITLE_AUTHORS = 16 as const;

/** Maximum bytes of one author's name on a `WantedTitle`. */
export const MAX_WANTED_TITLE_AUTHOR_BYTES = 256 as const;

/**
 * Maximum bytes of refreshed credentials a storefront hands back
 * (`ScanPage.refreshedCredentials`, `PlainFetch.refreshedCredentials`,
 * `QualityOffersResult.refreshedCredentials`,
 * `RefreshCredentialsResult.refreshedCredentials`).
 */
export const MAX_REFRESHED_CREDENTIAL_BYTES = 65536 as const;

/** Maximum bytes of an `EventReadRequest.after` / `EventReadPage.cursor`. */
export const MAX_EVENT_CURSOR_BYTES = 512 as const;

/** Maximum plugin / account identifier length (bytes). */
export const MAX_IDENTIFIER_BYTES = 64 as const;

/**
 * Maximum length (bytes) of an `Identifier.value` in the replies the host
 * checks (`MetadataEditions`, `WantedTitles`): a source id's 64-byte label,
 * a colon and 128 bytes of value.
 */
export const MAX_EXTERNAL_ID_BYTES = 193 as const;

/** Maximum `[triggers] crons` source length (bytes), as in `ScheduledController.cron`. */
export const MAX_CRON_BYTES = 128 as const;

/** Maximum granted config payload size (bytes). */
export const MAX_CONFIG_PAYLOAD_BYTES = 65536 as const;

/** Maximum decoded size of a domain-event scalar payload (not a stream). */
export const MAX_EVENT_PAYLOAD_BYTES = 65536 as const;

/**
 * Largest `KvNamespace` value in bytes; a `[[kv_namespaces]]` row may lower
 * its own cap but never raise it past this.
 */
export const MAX_KV_VALUE_BYTES = 1048576 as const;

/** Most files in one `PlainFetch.files` list; the host refuses more. */
export const MAX_FETCHED_FILES = 512 as const;

/** Longest `FetchedStream.key` / `FetchResume.key`, in bytes. */
export const MAX_FETCH_KEY_BYTES = 64 as const;

/** Longest `FetchedStream.validator` / `FetchResume.validator`, in bytes. */
export const MAX_FETCH_VALIDATOR_BYTES = 256 as const;

/** Most URLs in one `MediaDownloader.downloadMedia` call. */
export const MAX_DOWNLOAD_URLS = 32 as const;

/**
 * Largest image body `MediaDownloader.downloadMedia` may return for one URL
 * (`media = image`).
 */
export const MAX_IMAGE_BYTES = 10485760 as const;

/**
 * Largest audio body `MediaDownloader.downloadMedia` may return for one URL
 * (`media = audio`): a storefront's sample of up to ten minutes at a store's
 * own bitrate.
 */
export const MAX_AUDIO_BYTES = 33554432 as const;

/**
 * Longest cache header value, in bytes, `MediaDownloader.downloadMedia` carries in
 * either direction (a condition the host sends, a header the server sent).
 * The host ignores a longer header the fetcher returns.
 */
export const MAX_DOWNLOAD_HEADER_BYTES = 1024 as const;

/**
 * Largest metadata file `MetadataFiles.parse` reads and `MetadataFiles.render`
 * returns. The host skips a larger sidecar before any plugin sees it.
 */
export const MAX_METADATA_FILE_BYTES = 262144 as const;

/** Longest description a `MetadataFileRecord` carries, in UTF-8 bytes. */
export const MAX_METADATA_FILE_DESCRIPTION_BYTES = 65536 as const;

/**
 * Longest other text value in a `MetadataFileRecord` (a title, a name, a
 * genre, a chapter title), in UTF-8 bytes.
 */
export const MAX_METADATA_FILE_TEXT_BYTES = 1024 as const;

/**
 * Most entries in each list of a `MetadataFileRecord` other than chapters
 * (credits, genres, tags, identifiers, series).
 */
export const MAX_METADATA_FILE_LIST_ENTRIES = 256 as const;

/** Most chapters in a `MetadataFileRecord`. */
export const MAX_METADATA_FILE_CHAPTERS = 2000 as const;

/**
 * Longest `NotificationMessage.title` and `NotificationField` name, in UTF-8
 * bytes.
 */
export const MAX_NOTIFICATION_TITLE_BYTES = 256 as const;

/** Longest `NotificationMessage.text` or `markdown`, in UTF-8 bytes. */
export const MAX_NOTIFICATION_TEXT_BYTES = 16384 as const;

/** Longest `NotificationMessage.html`, in UTF-8 bytes. */
export const MAX_NOTIFICATION_HTML_BYTES = 65536 as const;

/** Most `NotificationField`s on one message or raise. */
export const MAX_NOTIFICATION_FIELDS = 25 as const;

/**
 * Longest `NotificationField.value`, link, group key or alert key, in UTF-8
 * bytes.
 */
export const MAX_NOTIFICATION_FIELD_BYTES = 1024 as const;

/** Longest destination address document (`addressJson`), in UTF-8 bytes. */
export const MAX_NOTIFIER_ADDRESS_BYTES = 4096 as const;

/** Largest `MessageThemeLogo.png`, in bytes. */
export const MAX_MESSAGE_THEME_LOGO_BYTES = 32768 as const;

/**
 * Most `NotifyRecipientResult`s one `Notifier.send` answers, and most
 * recipient keys `NotifySendParams.recipients` names.
 */
export const MAX_NOTIFY_RECIPIENTS = 50 as const;

/** Longest recipient key, in bytes. */
export const MAX_NOTIFY_RECIPIENT_KEY_BYTES = 64 as const;

/** Longest diagnostic code (`550 5.1.1`), in bytes. */
export const MAX_NOTIFY_CODE_BYTES = 32 as const;

/** Most `NotifyDeliveryReport`s one `NotificationRaiser.report` takes. */
export const MAX_NOTIFY_REPORTS = 100 as const;

/** Most `NotifyDeliverabilityCheck`s one deliverability report lists. */
export const MAX_DELIVERABILITY_CHECKS = 8 as const;

/** Most `NotifyDeliverabilityAdvice` entries one deliverability report lists. */
export const MAX_DELIVERABILITY_ADVICE = 32 as const;

/**
 * Longest `Notifier.checkDeliverability` may run, in milliseconds: checkers
 * that read a delivered message need time for it to arrive.
 */
export const DELIVERABILITY_CHECK_DEADLINE_MS = 120000 as const;

/**
 * Largest `ObservabilityBatch.body` the host sends, in bytes (480 KiB); a
 * destination may declare a smaller `[observability] max_batch_bytes`. The
 * call that carries it, envelope included, stays under the 512 KiB a call to
 * a workerd guest may hold.
 */
export const MAX_OBSERVABILITY_BATCH_BYTES = 491520 as const;

/**
 * Longest one `ObservabilityDestination` handler call may run, in
 * milliseconds; a call past it is cancelled and its batch retried.
 */
export const OBSERVABILITY_CALL_DEADLINE_MS = 30000 as const;

/**
 * Longest message in an `ObservabilityOutcome`, in UTF-8 bytes; the host
 * keeps the first this many.
 */
export const MAX_OBSERVABILITY_MESSAGE_BYTES = 1024 as const;

/**
 * Longest wait an `ObservabilityOutcome.retry` may ask for, in milliseconds;
 * a longer `retryAfterMs` is cut to it.
 */
export const MAX_OBSERVABILITY_RETRY_AFTER_MS = 300000 as const;

/** Largest `ObservabilityQuery.sql`, in UTF-8 bytes. */
export const MAX_OBSERVABILITY_QUERY_SQL_BYTES = 16384 as const;

/** Most rows one `ObservabilityDestination.query` answer carries. */
export const MAX_OBSERVABILITY_QUERY_ROWS = 10000 as const;

/**
 * Largest `ObservabilityRows.rows`, in bytes (480 KiB), so the answer
 * fits the 512 KiB a call to a workerd guest may hold; a store cuts the
 * rows to fit and sets `truncated`.
 */
export const MAX_OBSERVABILITY_QUERY_REPLY_BYTES = 491520 as const;

/** Most columns one `ObservabilityDestination.query` answer carries. */
export const MAX_OBSERVABILITY_QUERY_COLUMNS = 256 as const;

/**
 * Largest `ObservabilityHotRows` answer: its tables' Parquet bytes and its
 * `skipKeys` together (40 KiB), so one answer fits a 64 KiB node queue
 * message once base64-encoded. A store whose recent rows are larger pages
 * them out instead and answers `pagedOut`.
 */
export const MAX_OBSERVABILITY_HOT_ROWS_BYTES = 40960 as const;

/**
 * Most keys in one `ObservabilityHotRows.skipKeys`; a store with more files
 * in flight pages out instead.
 */
export const MAX_OBSERVABILITY_HOT_SKIP_KEYS = 16 as const;

/**
 * Most `ObservabilityQuery.extraRows` entries (32 stores, three tables
 * each).
 */
export const MAX_OBSERVABILITY_QUERY_EXTRA_TABLES = 96 as const;

/** Most `ObservabilityQuery.skipKeys` (32 stores' `skipKeys`). */
export const MAX_OBSERVABILITY_QUERY_SKIP_KEYS = 512 as const;

/**
 * Most `ObservabilityQuery.pagedOutKeys` (32 stores' `pagedOutFiles`), and
 * so most `ObservabilityRows.omittedKeys`.
 */
export const MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS = 512 as const;

/** Most blobs one `DataPoint` carries (Workers Analytics Engine's limit). */
export const MAX_DATA_POINT_BLOBS = 20 as const;

/** Most doubles one `DataPoint` carries (Workers Analytics Engine's limit). */
export const MAX_DATA_POINT_DOUBLES = 20 as const;

/** Most indexes one `DataPoint` carries (Workers Analytics Engine's limit). */
export const MAX_DATA_POINT_INDEXES = 1 as const;

/** Largest total size of one `DataPoint`'s blobs, in bytes (16 KiB). */
export const MAX_DATA_POINT_BLOB_BYTES = 16384 as const;

/** Largest `DataPoint` index, in bytes. */
export const MAX_DATA_POINT_INDEX_BYTES = 96 as const;

/**
 * Most `Activity` calls (lookups and changes together) one plugin session may
 * make in a minute; later calls answer `rate_limited`.
 */
export const ACTIVITY_CALLS_PER_MINUTE = 120 as const;

/**
 * Most `Patrons` calls one plugin session may make in a minute; later calls
 * answer `rate_limited`.
 */
export const PATRON_CALLS_PER_MINUTE = 60 as const;

/**
 * Most entries in one `ActivityPage` or `PatronPage`; also what a `limit` of 0
 * asks for.
 */
export const MAX_ACTIVITY_PAGE = 200 as const;

/** Longest cursor of an `ActivityPage` or `PatronPage`, in UTF-8 bytes. */
export const MAX_ACTIVITY_CURSOR_BYTES = 512 as const;

/**
 * Longest book, series or person identifier in an `Activity` call, in UTF-8
 * bytes.
 */
export const MAX_ACTIVITY_ID_BYTES = 256 as const;

/** Longest `WishAdd.title` or `WishAdd.authors`, in UTF-8 bytes. */
export const MAX_WISH_TEXT_BYTES = 1024 as const;

/** Longest `PatronLinkParams.externalId`, in UTF-8 bytes. */
export const MAX_PATRON_EXTERNAL_ID_BYTES = 256 as const;

/** Longest `PatronLinkParams.label`, in UTF-8 bytes. */
export const MAX_PATRON_LINK_LABEL_BYTES = 128 as const;

/**
 * Characters of a link code (`[link_codes]`), in Crockford's base 32 and
 * without the hyphen the web app shows in the middle.
 */
export const LINK_CODE_CHARS = 8 as const;

/** How long a link code works, in milliseconds (ten minutes). */
export const LINK_CODE_LIFETIME_MS = 600000 as const;

/**
 * Most `Library` calls one plugin session may make in a minute; later calls
 * answer `rate_limited`.
 */
export const LIBRARY_CALLS_PER_MINUTE = 120 as const;

/**
 * Most `Discover` calls one plugin session may make in a minute; later calls
 * answer `rate_limited`. Lower than the others because a search asks the
 * stores.
 */
export const DISCOVER_CALLS_PER_MINUTE = 20 as const;

/** Most books in one `StoreBookPage`; also what a `limit` of 0 asks for. */
export const MAX_STORE_BOOK_PAGE = 48 as const;

/** Longest `BookSearch.query` or `StoreSearch.query`, in UTF-8 bytes. */
export const MAX_SEARCH_TEXT_BYTES = 256 as const;

/**
 * Most audio files in one `FingerprintedCopy`. A copy in more files is left
 * out of the listing.
 */
export const MAX_FINGERPRINT_FILES = 2000 as const;

/** Most bytes one `Library.fingerprint` call answers. */
export const MAX_FINGERPRINT_READ_BYTES = 131072 as const;

/**
 * Most data points one invocation may write across all its
 * `MetricsDataset` bindings; later writes answer `limit_exceeded`.
 */
export const MAX_DATA_POINTS_PER_INVOCATION = 250 as const;

/**
 * Most data points a plugin instance keeps in a minute before the host
 * samples them (equitably per index, each kept point weighted by its
 * sample interval, as Workers Analytics Engine does).
 */
export const DATA_POINTS_PER_MINUTE = 1000 as const;

/**
 * Most distinct blob combinations one dataset keeps per metrics interval;
 * further combinations fold into one series marked
 * `otel.metric.overflow = true`.
 */
export const MAX_DATASET_SERIES = 1000 as const;

/**
 * How a store's `invalid_params` message starts when it cannot read the
 * `ObservabilityQuery.extraRows` another replica handed over; the host
 * then asks again without them and names those replicas partial.
 */
export const OBSERVABILITY_EXTRA_ROWS_REFUSED = "extraRows" as const;

/**
 * The `ObservabilityHotRows.skipKeys` prefix that names files a replica
 * writes after it answered: `after:<writer as 16 hex digits>-<sequence>`
 * skips that writer's files with this sequence or a later one. In
 * `ObservabilityPagedOutFiles.keys` it names the same files as the ones the
 * replica wrote its rows to.
 */
export const OBSERVABILITY_HOT_ROWS_AFTER = "after:" as const;

/**
 * The event name of every log record in a `dataPoints` batch: one record
 * is one custom data point, its time the point's, its attributes
 * `bookclerk.plugin`, `bookclerk.dataset`, `index1`, `blob1` onwards,
 * `double1` onwards and `_sample_interval`.
 */
export const OBSERVABILITY_DATA_POINT_EVENT = "bookclerk.data_point" as const;

/**
 * Most `GenreLabel` paths one title record carries; the host keeps the first
 * this many.
 */
export const MAX_GENRE_LABELS = 64 as const;

/**
 * Most pieces one `GenreLabel` path holds; the host keeps the broadest this
 * many.
 */
export const MAX_GENRE_LABEL_PIECES = 8 as const;

/**
 * Longest `GenreLabelPiece.name` or `sourceId`, in UTF-8 bytes; the host
 * drops a longer piece.
 */
export const MAX_GENRE_LABEL_PIECE_BYTES = 256 as const;

/** Longest `AiModel.name`, in UTF-8 bytes (`@<plugin id>/<model id>`). */
export const MAX_AI_MODEL_NAME_BYTES = 192 as const;

/** Most models one `AiModels.models` reply lists. */
export const MAX_AI_MODELS = 64 as const;

/** Most texts in one `AiTextEmbeddingsInput`. */
export const MAX_AI_EMBED_TEXTS = 64 as const;

/** Longest text in an `AiTextEmbeddingsInput`, in UTF-8 bytes. */
export const MAX_AI_EMBED_TEXT_BYTES = 16384 as const;

/** Most numbers in one embedding vector. */
export const MAX_AI_EMBED_DIMENSIONS = 4096 as const;

/** Most language tags on one `AiModel`. */
export const MAX_AI_LANGUAGES = 64 as const;

/** Samples per second of the audio in an `AiSpeechToTextInput`. */
export const AI_SPEECH_SAMPLE_RATE_HZ = 16000 as const;

/**
 * Longest audio in one `AiSpeechToTextInput`, in bytes: 60 seconds of
 * 16-bit samples at `aiSpeechSampleRateHz`.
 */
export const MAX_AI_SPEECH_AUDIO_BYTES = 1920000 as const;

/** Most hints in one `AiSpeechToTextInput`. */
export const MAX_AI_SPEECH_HINTS = 64 as const;

/** Longest hint in an `AiSpeechToTextInput`, in UTF-8 bytes. */
export const MAX_AI_SPEECH_HINT_BYTES = 128 as const;

/** Longest `AiSpeechToTextOutput.text`, in UTF-8 bytes. */
export const MAX_AI_SPEECH_TEXT_BYTES = 16384 as const;

/** Most words in one `AiSpeechToTextOutput`. */
export const MAX_AI_SPEECH_WORDS = 1024 as const;

/** Longest `AiSpeechWord.text`, in UTF-8 bytes. */
export const MAX_AI_SPEECH_WORD_BYTES = 128 as const;

/** Most entries in `MetadataFileRenderParams.audioFiles`. */
export const MAX_METADATA_AUDIO_FILES = 4096 as const;

/** Longest `KvNamespace` key in UTF-8 bytes. */
export const MAX_KV_KEY_BYTES = 512 as const;

/**
 * Largest WebSocket message, text or binary, that `Sockets.send` accepts or
 * `SocketHandler.message` delivers.
 */
export const MAX_SOCKET_FRAME_BYTES = 262144 as const;

/** Largest per-socket attachment the host keeps for a sleeping guest. */
export const MAX_SOCKET_ATTACHMENT_BYTES = 2048 as const;

/** Most host-brokered sockets one plugin instance may hold open at once. */
export const MAX_SOCKETS_PER_INSTANCE = 8 as const;

/**
 * Most sockets into the library (accepted `Origin.connect` upgrades) one
 * relay ingress instance may hold at once, apart from `maxSocketsPerInstance`:
 * the host holds them in process, not in the socket broker.
 */
export const MAX_ORIGIN_SOCKETS_PER_INSTANCE = 256 as const;

/** Most heartbeat pairs one `Sockets.connect` may declare. */
export const MAX_SOCKET_AUTO_RESPONSES = 4 as const;

/** Largest heartbeat request or response frame, in bytes. */
export const MAX_SOCKET_AUTO_RESPONSE_BYTES = 256 as const;

/** Shortest `SocketHeartbeat.intervalMs`, in milliseconds (one second). */
export const MIN_SOCKET_HEARTBEAT_MS = 1000 as const;

/** Longest `SocketHeartbeat.intervalMs`, in milliseconds (one hour). */
export const MAX_SOCKET_HEARTBEAT_MS = 3600000 as const;

/** Most matchers in `SocketHeartbeat.acks`, and separately in its `requests`. */
export const MAX_SOCKET_HEARTBEAT_MATCHES = 4 as const;

/** Most trust anchors one `tls://` `Sockets.connect` may supply. */
export const MAX_SOCKET_TRUST_ANCHORS = 4 as const;

/** Largest DER certificate in `SocketConnectRequest.trustAnchors`, in bytes. */
export const MAX_SOCKET_TRUST_ANCHOR_BYTES = 8192 as const;

/** Longest `SocketConnectRequest.serverName`, in bytes (a DNS name's limit). */
export const MAX_SOCKET_SERVER_NAME_BYTES = 253 as const;

/** Longest `SocketConnectRequest.url`, in bytes. */
export const MAX_SOCKET_URL_BYTES = 2048 as const;

/** Most request headers, and separately subprotocols, on one `Sockets.connect`. */
export const MAX_SOCKET_HEADERS = 16 as const;

/**
 * Most header fields on one `Origin.fetch` request, and separately on its
 * response.
 */
export const MAX_ORIGIN_HEADERS = 128 as const;

/**
 * Largest total UTF-8 bytes of header names and values on one `Origin.fetch`
 * request, and separately on its response.
 */
export const MAX_ORIGIN_HEADER_BYTES = 65536 as const;

/** Longest `OriginRequest.target` (path and query), in bytes. */
export const MAX_ORIGIN_TARGET_BYTES = 8192 as const;

/** Longest `IngressStarted.origin`, in bytes. */
export const MAX_INGRESS_ORIGIN_BYTES = 253 as const;

/**
 * Largest body of an `OriginRefusal` (the library's answer to a WebSocket
 * upgrade it did not accept), in bytes; a longer body is cut to this.
 */
export const MAX_ORIGIN_REFUSAL_BODY_BYTES = 65536 as const;

/** Most deliveries one `Webhooks.pull` returns. */
export const MAX_WEBHOOK_PULL_BATCH = 100 as const;

/** Longest `WebhookDelivery.leaseId`, in bytes. */
export const MAX_WEBHOOK_LEASE_ID_BYTES = 128 as const;

/** Longest `Webhooks.pull` visibility timeout, in milliseconds (12 hours). */
export const MAX_WEBHOOK_VISIBILITY_MS = 43200000 as const;

/**
 * Largest stored webhook request body, in bytes (1 MiB); a `[[webhooks]]`
 * row may lower its own cap but never raise it past this.
 */
export const MAX_WEBHOOK_BODY_BYTES = 1048576 as const;

/** Longest `SignInOffer.path`, in bytes. */
export const MAX_SIGN_IN_PATH_BYTES = 256 as const;

/** Longest `SignInRequest.target` (path and query), in bytes. */
export const MAX_SIGN_IN_TARGET_BYTES = 8192 as const;

/**
 * Most header fields on one `SignInRequest`, and separately on its
 * `SignInResponse`.
 */
export const MAX_SIGN_IN_HEADERS = 64 as const;

/**
 * Largest total UTF-8 bytes of header names and values on one
 * `SignInRequest`, and separately on its `SignInResponse`.
 */
export const MAX_SIGN_IN_HEADER_BYTES = 32768 as const;

/**
 * Largest `SignInRequest.body` the host forwards, in bytes (1 MiB); a longer
 * browser request is refused with `413` before the guest sees it.
 */
export const MAX_SIGN_IN_REQUEST_BODY_BYTES = 1048576 as const;

/**
 * Largest `SignInResponse.body` the host serves, in bytes (8 MiB); a longer
 * answer is refused with `502`.
 */
export const MAX_SIGN_IN_RESPONSE_BODY_BYTES = 8388608 as const;

/** Most fields on one `SignInForm`. */
export const MAX_SIGN_IN_FORM_FIELDS = 16 as const;

/** Most options on one `SignInField`. */
export const MAX_SIGN_IN_FIELD_OPTIONS = 64 as const;

/**
 * Longest text on one `SignInForm` (each label, message, name and value), in
 * bytes.
 */
export const MAX_SIGN_IN_FORM_TEXT_BYTES = 1024 as const;

/**
 * Most request headers a `[[webhooks]]` row keeps; a delivery also carries
 * `content-type`, so it holds at most one more.
 */
export const MAX_WEBHOOK_HEADERS = 16 as const;

/** Longest `[[webhooks]]` name, in bytes. */
export const MAX_WEBHOOK_NAME_BYTES = 32 as const;

/** Longest kept request header value, in bytes. */
export const MAX_WEBHOOK_HEADER_VALUE_BYTES = 8192 as const;

/** Largest `WebhookResponse.body`, in bytes. */
export const MAX_WEBHOOK_RESPONSE_BYTES = 262144 as const;

/**
 * Longest a `[[webhooks]]` row may give its plugin to answer a request, in
 * milliseconds.
 */
export const MAX_WEBHOOK_RESPONSE_MS = 10000 as const;

/** Longest `ProvisionGrant.token`, in bytes. */
export const MAX_PROVISION_TOKEN_BYTES = 4096 as const;

/** Longest `ProvisionedSecret.value`, in bytes. */
export const MAX_PROVISION_SECRET_BYTES = 1024 as const;

/** Most credentials one `Provisioned` returns. */
export const MAX_PROVISION_SECRETS = 16 as const;

/**
 * Largest `Provisioned.settingsJson` and `ProvisionRequest.inputsJson`, in
 * bytes.
 */
export const MAX_PROVISION_SETTINGS_BYTES = 16384 as const;

/** Most lines in `Provisioned.summary`. */
export const MAX_PROVISION_SUMMARY_LINES = 8 as const;

/** Longest line of `Provisioned.summary`, in bytes. */
export const MAX_PROVISION_SUMMARY_LINE_BYTES = 200 as const;

/** Largest `KvNamespace` metadata JSON text in bytes. */
export const MAX_KV_METADATA_BYTES = 1024 as const;

/**
 * Most entries in each list of a `NetworkGrant` (fetch hosts, TCP
 * destinations, network settings).
 */
export const MAX_NETWORK_GRANT_ENTRIES = 256 as const;

/** Longest `Bindings.hostEnv` value, in bytes; a longer variable is left out. */
export const MAX_HOST_ENV_VALUE_BYTES = 8192 as const;

/** Longest `Bindings.hostFiles` file, in bytes; a larger file is left out. */
export const MAX_HOST_FILE_BYTES = 16384 as const;

/**
 * Most bytes of all `Bindings.hostFiles` contents together; files past it
 * are left out.
 */
export const MAX_HOST_FILES_TOTAL_BYTES = 32768 as const;

/** Most entries in `Bindings.hostFiles`. */
export const MAX_HOST_FILE_ENTRIES = 64 as const;

/**
 * Longest database subscription channel name (`DbCommitNotice.channel`,
 * `subscribe` channels), in bytes.
 */
export const MAX_SUBSCRIPTION_CHANNEL_BYTES = 32 as const;

/** Most channels one `AdapterDatabaseSession.subscribe` names. */
export const MAX_SUBSCRIPTION_CHANNELS = 16 as const;

/** Most `commitNotices` on one `AdapterExecuteRequest`. */
export const MAX_COMMIT_NOTICES_PER_REQUEST = 16 as const;

/**
 * Most `locks` (and most `skipLockedStatements`) on one
 * `AdapterExecuteRequest`.
 */
export const MAX_TXN_LOCKS_PER_REQUEST = 16 as const;

/** Longest transaction lock name (`AdapterExecuteRequest.locks`), in bytes. */
export const MAX_TXN_LOCK_NAME_BYTES = 64 as const;

/**
 * Longest wait one `AdapterDatabaseSession.awaitNotifications` may ask for,
 * in milliseconds; a longer `waitMs` is shortened to this.
 */
export const MAX_NOTIFICATION_WAIT_MS = 30000 as const;

/** Most identifiers one `MetadataProvider.editions` call asks about. */
export const MAX_METADATA_EDITION_IDS = 50 as const;

/** Most editions one `MetadataEditionGroup` lists. */
export const MAX_METADATA_GROUP_EDITIONS = 64 as const;

/**
 * Most identifiers in one `MetadataEditionGroup.workIdentifiers` or
 * `otherIdentifiers`.
 */
export const MAX_METADATA_GROUP_IDENTIFIERS = 512 as const;

/**
 * Most identifiers one `MetadataProvider.passages` call sends: the identifiers
 * of one work's editions and of the work itself.
 */
export const MAX_PASSAGE_IDS = 64 as const;

/** Most language tags one `MetadataProvider.passages` call asks for. */
export const MAX_PASSAGE_LANGUAGES = 8 as const;

/** Most passages one `MetadataProvider.passages` reply carries. */
export const MAX_PASSAGES = 8 as const;

/** Longest passage text, in UTF-8 bytes. */
export const MAX_PASSAGE_BYTES = 65536 as const;

/** Longest `MetadataPassage.sourceUrl`, `title` or `revision`, in UTF-8 bytes. */
export const MAX_PASSAGE_FIELD_BYTES = 2048 as const;

/** Most `PersonId` entries one `MetadataProvider.person` call sends. */
export const MAX_PERSON_IDS = 16 as const;

/** Most work identifiers one `MetadataProvider.person` call sends. */
export const MAX_PERSON_WORK_IDS = 32 as const;

/** Most language tags one `MetadataProvider.person` call asks for. */
export const MAX_PERSON_LANGUAGES = 8 as const;

/**
 * Most biographies, and most pictures, one `MetadataProvider.person` reply
 * carries.
 */
export const MAX_PERSON_ENTRIES = 8 as const;

/** Longest biography text, in UTF-8 bytes. */
export const MAX_BIOGRAPHY_BYTES = 32768 as const;

/**
 * Longest address, revision, title, name or credit in a
 * `MetadataProvider.person` call or reply, in UTF-8 bytes.
 */
export const MAX_PERSON_FIELD_BYTES = 2048 as const;

/**
 * Longest `PersonBiography.sourceName`, `PersonPicture.sourceName` and
 * `PersonPicture.licence`, in UTF-8 bytes.
 */
export const MAX_PERSON_LABEL_BYTES = 128 as const;

/** Maximum already-separated operations in one plugin-owned migration. */
export const MAX_PLUGIN_MIGRATION_OPS = 256 as const;

/** Maximum already-separated operations across one `databaseMigrations` registration. */
export const MAX_PLUGIN_MIGRATION_TOTAL_OPS = 2048 as const;

/**
 * Maximum aggregate UTF-8 bytes of plugin migration ids plus SQL in one `databaseMigrations` registration.
 */
export const MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES = 262144 as const;

/** Guest honors scalar / stream-window / list-page caps (`rpc.scalarLimits`). */
export const FEATURE_SCALAR_LIMITS = "rpc.scalarLimits" as const;

/** Media moves through transferred `ByteRange` / `ByteSource` streams (`rpc.streams`). */
export const FEATURE_STREAMS = "rpc.streams" as const;

/** Guest implements server-side `Destination.copy` (`storage.copy`). */
export const FEATURE_STORAGE_COPY = "storage.copy" as const;

/** Guest implements `Destination.move` (`storage.move`). */
export const FEATURE_STORAGE_MOVE = "storage.move" as const;

/** Guest implements `Destination.moveMany` (`storage.moveMany`). */
export const FEATURE_STORAGE_MOVE_MANY = "storage.moveMany" as const;

/**
 * Guest enforces object identity in the provider delete operation. One that
 * cannot tell until it asks the instance's service declares it and answers
 * `deleteIfMatch` with `unsupported` where the service does not enforce it.
 */
export const FEATURE_STORAGE_DELETE_IF_MATCH = "storage.deleteIfMatch" as const;

/** Guest implements `Destination.deleteMany` (`storage.deleteMany`). */
export const FEATURE_STORAGE_DELETE_MANY = "storage.deleteMany" as const;

/** Guest implements `Destination.headMany` (`storage.headMany`). */
export const FEATURE_STORAGE_HEAD_MANY = "storage.headMany" as const;

/** Guest enforces `WriteOptions.ifMatch` / `ifNoneMatch` (`storage.conditionalWrite`). */
export const FEATURE_STORAGE_CONDITIONAL_WRITE = "storage.conditionalWrite" as const;

/**
 * Guest enforces `WriteOptions.ifMatch` / `ifNoneMatch` by writing, then
 * checking and withdrawing its write when another got in first
 * (`storage.checkedWrite`); a reader may briefly see the losing write.
 */
export const FEATURE_STORAGE_CHECKED_WRITE = "storage.checkedWrite" as const;

/** Guest implements `Destination.changes` (`storage.changes`). */
export const FEATURE_STORAGE_CHANGES = "storage.changes" as const;

/** Guest implements `Destination.translateKeys` (`storage.translateKeys`). */
export const FEATURE_STORAGE_TRANSLATE_KEYS = "storage.translateKeys" as const;

/**
 * Guest enforces `MoveOptions.ifSourceMatch` on `Destination.move` itself:
 * it moves only the listed object and refuses a changed source with
 * `conflict` (`storage.conditionedMove`). Where it cannot rename atomically
 * it may copy the listed bytes to the target, keep the source and still
 * answer `conflict`, so a caller must expect a published target after a
 * conflict. Without it a host that needs the guarantee copies and then
 * calls `deleteIfMatch`.
 */
export const FEATURE_STORAGE_CONDITIONED_MOVE = "storage.conditionedMove" as const;

/**
 * What happened to an object in a change feed. Unknown codes are kept and
 * treated as `changed`.
 *
 * Ordinal-ordered `ObjectChangeKind` wire names (index = Cap'n Proto ordinal).
 */
export const OBJECT_CHANGE_KINDS = ["changed", "upserted", "removed"] as const;

/** Union of `OBJECT_CHANGE_KINDS` wire names. */
export type ObjectChangeKind = (typeof OBJECT_CHANGE_KINDS)[number];

/**
 * How a setting's destination is reached.
 *
 * Ordinal-ordered `SettingNetworkKind` wire names (index = Cap'n Proto ordinal).
 */
export const SETTING_NETWORK_KINDS = ["fetch", "tcp"] as const;

/** Union of `SETTING_NETWORK_KINDS` wire names. */
export type SettingNetworkKind = (typeof SETTING_NETWORK_KINDS)[number];

/**
 * Where a network setting's destination stands.
 *
 * Ordinal-ordered `SettingGrantState` wire names (index = Cap'n Proto ordinal).
 */
export const SETTING_GRANT_STATES = ["approved", "pending", "unset", "invalid"] as const;

/** Union of `SETTING_GRANT_STATES` wire names. */
export type SettingGrantState = (typeof SETTING_GRANT_STATES)[number];

/**
 * Stable `PluginError.code` strings. Unknown future codes are forwarded
 * as-is; SDKs surface them as a local `unknown` while keeping the raw wire
 * code.
 *
 * Wire strings of `PluginErrorCode` in ordinal order (snake_case `Text` codes).
 */
export const PLUGIN_ERROR_CODES = ["invalid_params", "unauthorized", "forbidden", "not_found", "unavailable", "unsupported", "internal", "payload_too_large", "deadline_exceeded", "invalid_cursor", "cancelled", "conflict", "limit_exceeded", "rate_limited", "network_not_granted", "transaction_aborted", "outcome_unknown"] as const;

/** Union of `PLUGIN_ERROR_CODES` wire names. */
export type PluginErrorCode = (typeof PLUGIN_ERROR_CODES)[number];

/**
 * Named entrypoint a plugin exports (Cloudflare Workers named-entrypoint
 * analogue). Each value is a capability the host calls over RPC; triggers on
 * the default entrypoint (`event`, `job`) are declared separately.
 *
 * Ordinal-ordered `Entrypoint` wire names (index = Cap'n Proto ordinal).
 */
export const ENTRYPOINTS = ["storefront", "storage", "databaseAdapter", "remoteLibrary", "cli", "oidc", "metadata", "mediaDownload", "metadataFiles", "notifier", "ingress", "ai", "provisioning", "observabilityDestination"] as const;

/** Union of `ENTRYPOINTS` wire names. */
export type Entrypoint = (typeof ENTRYPOINTS)[number];

/**
 * How `readPersonalState` and `writePersonalState` name titles.
 *
 * Ordinal-ordered `PersonalMatch` wire names (index = Cap'n Proto ordinal).
 */
export const PERSONAL_MATCHS = ["products", "identifiers"] as const;

/** Union of `PERSONAL_MATCHS` wire names. */
export type PersonalMatch = (typeof PERSONAL_MATCHS)[number];

/**
 * What kind of scale a store rates titles on.
 *
 * Ordinal-ordered `RatingScaleKind` wire names (index = Cap'n Proto ordinal).
 */
export const RATING_SCALE_KINDS = ["wholeStars", "halfStars", "points", "thumbs"] as const;

/** Union of `RATING_SCALE_KINDS` wire names. */
export type RatingScaleKind = (typeof RATING_SCALE_KINDS)[number];

/**
 * Where the account holder is with a title on a store that tracks reading.
 *
 * Ordinal-ordered `ReadingStatus` wire names (index = Cap'n Proto ordinal).
 */
export const READING_STATUSS = ["unknown", "none", "wantToRead", "reading", "read", "didNotFinish"] as const;

/** Union of `READING_STATUSS` wire names. */
export type ReadingStatus = (typeof READING_STATUSS)[number];

/**
 * Portal Accounts connect mode for storefronts.
 *
 * Ordinal-ordered `PortalAuthMode` wire names (index = Cap'n Proto ordinal).
 */
export const PORTAL_AUTH_MODES = ["unspecified", "password", "oauth", "none"] as const;

/** Union of `PORTAL_AUTH_MODES` wire names. */
export type PortalAuthMode = (typeof PORTAL_AUTH_MODES)[number];

/**
 * Value kind for a `CliArgSpec`.
 *
 * Ordinal-ordered `CliArgKind` wire names (index = Cap'n Proto ordinal).
 */
export const CLI_ARG_KINDS = ["string", "bool", "int", "path"] as const;

/** Union of `CLI_ARG_KINDS` wire names. */
export type CliArgKind = (typeof CLI_ARG_KINDS)[number];

/**
 * What a `SignInField` holds.
 *
 * Ordinal-ordered `SignInFieldKind` wire names (index = Cap'n Proto ordinal).
 */
export const SIGN_IN_FIELD_KINDS = ["username", "password", "choice", "hidden"] as const;

/** Union of `SIGN_IN_FIELD_KINDS` wire names. */
export type SignInFieldKind = (typeof SIGN_IN_FIELD_KINDS)[number];

/**
 * What family of creative work a record describes (FRBR work). Every record
 * names one: `unspecified` is refused by the host, so a guest that forgets
 * the field fails instead of silently describing a book. Whether a podcast
 * work is a show or an episode is structural, not a kind: an episode names
 * its show through `parentProductId`, a show names no parent.
 *
 * Ordinal-ordered `WorkKind` wire names (index = Cap'n Proto ordinal).
 */
export const WORK_KINDS = ["unspecified", "book", "podcast"] as const;

/** Union of `WORK_KINDS` wire names. */
export type WorkKind = (typeof WORK_KINDS)[number];

/**
 * How a work is realised (FRBR expression): the kind of content you get,
 * independent of the carrier. A translation is not a kind: the expression's
 * language and its translator credits say it. `unspecified` is refused.
 *
 * Ordinal-ordered `ExpressionKind` wire names (index = Cap'n Proto ordinal).
 */
export const EXPRESSION_KINDS = ["unspecified", "text", "narration", "dramatisation", "graphic", "originalAudio"] as const;

/** Union of `EXPRESSION_KINDS` wire names. */
export type ExpressionKind = (typeof EXPRESSION_KINDS)[number];

/**
 * Carrier of an edition (FRBR manifestation): what form you receive.
 * Whether the host acquires an edition depends on the storefront's
 * `MediaSupport.fetches` and what the host supports, not on this value
 * alone. `unspecified` is refused.
 *
 * Ordinal-ordered `MediaKind` wire names (index = Cap'n Proto ordinal).
 */
export const MEDIA_KINDS = ["unspecified", "audio", "ebook", "print"] as const;

/** Union of `MEDIA_KINDS` wire names. */
export type MediaKind = (typeof MEDIA_KINDS)[number];

/**
 * Scheme of an external identifier. The scheme fixes whether the id names a
 * work or an edition, and whether it is strong (unique) or weak (shared).
 *
 * Ordinal-ordered `IdentifierScheme` wire names (index = Cap'n Proto ordinal).
 */
export const IDENTIFIER_SCHEMES = ["isbn", "asin", "openLibraryEdition", "openLibraryWork", "hardcoverBook", "hardcoverEdition", "catalogEdition", "catalogWork", "sourceEdition", "sourceWork"] as const;

/** Union of `IDENTIFIER_SCHEMES` wire names. */
export type IdentifierScheme = (typeof IDENTIFIER_SCHEMES)[number];

/**
 * A contributor's responsibility for a work, expression or edition.
 *
 * Ordinal-ordered `CreditRole` wire names (index = Cap'n Proto ordinal).
 */
export const CREDIT_ROLES = ["author", "narrator", "translator", "editor", "illustrator", "publisher", "host", "cast", "adaptor"] as const;

/** Union of `CREDIT_ROLES` wire names. */
export type CreditRole = (typeof CREDIT_ROLES)[number];

/**
 * Which level a credit attaches to. Ordinal 0 is the role's usual level, so
 * a guest sets this only when a credit departs from it.
 *
 * Ordinal-ordered `CreditLevel` wire names (index = Cap'n Proto ordinal).
 */
export const CREDIT_LEVELS = ["roleDefault", "work", "expression", "edition"] as const;

/** Union of `CREDIT_LEVELS` wire names. */
export type CreditLevel = (typeof CREDIT_LEVELS)[number];

/**
 * On what terms an account holds a scanned title (`ScanBook.entitlement`).
 *
 * Ordinal-ordered `ScanEntitlement` wire names (index = Cap'n Proto ordinal).
 */
export const SCAN_ENTITLEMENTS = ["unspecified", "purchase", "membership", "loan", "free"] as const;

/** Union of `SCAN_ENTITLEMENTS` wire names. */
export type ScanEntitlement = (typeof SCAN_ENTITLEMENTS)[number];

/**
 * Whether an account can download or play a scanned title now
 * (`ScanBook.access`).
 *
 * Ordinal-ordered `HoldingAccess` wire names (index = Cap'n Proto ordinal).
 */
export const HOLDING_ACCESSS = ["unspecified", "available", "ended"] as const;

/** Union of `HOLDING_ACCESSS` wire names. */
export type HoldingAccess = (typeof HOLDING_ACCESSS)[number];

/**
 * What one fetched file is to the edition it belongs to.
 *
 * Ordinal-ordered `FetchedFileRole` wire names (index = Cap'n Proto ordinal).
 */
export const FETCHED_FILE_ROLES = ["unspecified", "part", "whole", "cover", "catalogRecord", "annotations", "archive", "companionPdf"] as const;

/** Union of `FETCHED_FILE_ROLES` wire names. */
export type FetchedFileRole = (typeof FETCHED_FILE_ROLES)[number];

/**
 * What a storefront's chapter markers mark (`PlainFetch.chapterKind`).
 *
 * Ordinal-ordered `ChapterKind` wire names (index = Cap'n Proto ordinal).
 */
export const CHAPTER_KINDS = ["unknown", "chapters", "tracks"] as const;

/** Union of `CHAPTER_KINDS` wire names. */
export type ChapterKind = (typeof CHAPTER_KINDS)[number];

/**
 * Catalog search ordering.
 *
 * Ordinal-ordered `CatalogSort` wire names (index = Cap'n Proto ordinal).
 */
export const CATALOG_SORTS = ["relevance", "popularity", "rating", "title", "author"] as const;

/** Union of `CATALOG_SORTS` wire names. */
export type CatalogSort = (typeof CATALOG_SORTS)[number];

/**
 * Catalog search facet restricting which field the query matches.
 *
 * Ordinal-ordered `CatalogField` wire names (index = Cap'n Proto ordinal).
 */
export const CATALOG_FIELDS = ["any", "author", "narrator", "series", "genre"] as const;

/** Union of `CATALOG_FIELDS` wire names. */
export type CatalogField = (typeof CATALOG_FIELDS)[number];

/**
 * How a purchase-hint query names the title to price.
 *
 * Ordinal-ordered `PriceLookup` wire names (index = Cap'n Proto ordinal).
 */
export const PRICE_LOOKUPS = ["unspecified", "product", "isbn", "asin", "title"] as const;

/** Union of `PRICE_LOOKUPS` wire names. */
export type PriceLookup = (typeof PRICE_LOOKUPS)[number];

/**
 * Whether an edition is abridged.
 *
 * Ordinal-ordered `Abridgement` wire names (index = Cap'n Proto ordinal).
 */
export const ABRIDGEMENTS = ["unknown", "unabridged", "abridged"] as const;

/** Union of `ABRIDGEMENTS` wire names. */
export type Abridgement = (typeof ABRIDGEMENTS)[number];

/**
 * Whether a store sells an edition for its membership credits.
 *
 * Ordinal-ordered `CreditSale` wire names (index = Cap'n Proto ordinal).
 */
export const CREDIT_SALES = ["unknown", "accepted", "refused"] as const;

/** Union of `CREDIT_SALES` wire names. */
export type CreditSale = (typeof CREDIT_SALES)[number];

/**
 * Whether an edition is marked as explicit (adult) content. A patron scope
 * can hide explicit editions; `unknown` and `clean` editions stay visible.
 *
 * Ordinal-ordered `Explicitness` wire names (index = Cap'n Proto ordinal).
 */
export const EXPLICITNESSS = ["unknown", "clean", "explicit"] as const;

/** Union of `EXPLICITNESSS` wire names. */
export type Explicitness = (typeof EXPLICITNESSS)[number];

/**
 * Order of `ContentSource.listReviews`.
 *
 * Ordinal-ordered `CustomerReviewSort` wire names (index = Cap'n Proto ordinal).
 */
export const CUSTOMER_REVIEW_SORTS = ["mostHelpful", "mostRecent"] as const;

/** Union of `CUSTOMER_REVIEW_SORTS` wire names. */
export type CustomerReviewSort = (typeof CUSTOMER_REVIEW_SORTS)[number];

/**
 * What kind of list a feed is, so the host can word and place its shelf.
 *
 * Ordinal-ordered `FeedKind` wire names (index = Cap'n Proto ordinal).
 */
export const FEED_KINDS = ["unspecified", "bestseller", "deals", "editorial", "award"] as const;

/** Union of `FEED_KINDS` wire names. */
export type FeedKind = (typeof FEED_KINDS)[number];

/**
 * Audio codec of a stream a store offers (`QualityOffer.codec`). Spelled as
 * the host's probed codecs are, so an offer compares with a held file.
 *
 * Ordinal-ordered `OfferedCodec` wire names (index = Cap'n Proto ordinal).
 */
export const OFFERED_CODECS = ["unknown", "aac", "alac", "flac", "mp3", "opus", "vorbis", "eac3", "ac4"] as const;

/** Union of `OFFERED_CODECS` wire names. */
export type OfferedCodec = (typeof OFFERED_CODECS)[number];

/**
 * AAC profile of an offered AAC stream (`QualityOffer.aacProfile`).
 *
 * Ordinal-ordered `OfferedAacProfile` wire names (index = Cap'n Proto ordinal).
 */
export const OFFERED_AAC_PROFILES = ["unknown", "lc", "he", "heV2", "xhe"] as const;

/** Union of `OFFERED_AAC_PROFILES` wire names. */
export type OfferedAacProfile = (typeof OFFERED_AAC_PROFILES)[number];

/**
 * Why the host opens a plugin's entrypoints (`Invocation.purpose`).
 *
 * Ordinal-ordered `InvocationPurpose` wire names (index = Cap'n Proto ordinal).
 */
export const INVOCATION_PURPOSES = ["serve", "provision"] as const;

/** Union of `INVOCATION_PURPOSES` wire names. */
export type InvocationPurpose = (typeof INVOCATION_PURPOSES)[number];

/**
 * What a passage tells about its work.
 *
 * Ordinal-ordered `PassageKind` wire names (index = Cap'n Proto ordinal).
 */
export const PASSAGE_KINDS = ["unspecified", "plot"] as const;

/** Union of `PASSAGE_KINDS` wire names. */
export type PassageKind = (typeof PASSAGE_KINDS)[number];

/**
 * The kind of public media `MediaDownloader.downloadMedia` downloads.
 *
 * Ordinal-ordered `RemoteMedia` wire names (index = Cap'n Proto ordinal).
 */
export const REMOTE_MEDIAS = ["image", "audio"] as const;

/** Union of `REMOTE_MEDIAS` wire names. */
export type RemoteMedia = (typeof REMOTE_MEDIAS)[number];

/**
 * A field of a `MetadataFileRecord`. Dialects declare in the manifest which
 * fields their format carries; a parsed record lists the ones its file
 * states, and a render request lists the ones to write.
 *
 * Ordinal-ordered `MetadataField` wire names (index = Cap'n Proto ordinal).
 */
export const METADATA_FIELDS = ["title", "subtitle", "description", "publisher", "publishedAt", "language", "genres", "tags", "abridgement", "expressionKind", "identifiers", "credits", "series", "chapters", "duration", "explicitness"] as const;

/** Union of `METADATA_FIELDS` wire names. */
export type MetadataField = (typeof METADATA_FIELDS)[number];

/**
 * How urgent a notification is. Routing rules carry a minimum severity.
 *
 * Ordinal-ordered `NotificationSeverity` wire names (index = Cap'n Proto ordinal).
 */
export const NOTIFICATION_SEVERITYS = ["info", "warning", "critical"] as const;

/** Union of `NOTIFICATION_SEVERITYS` wire names. */
export type NotificationSeverity = (typeof NOTIFICATION_SEVERITYS)[number];

/**
 * Who a notification type is for. The account audience is reserved to the
 * host; a plugin may declare only operational and patron types.
 *
 * Ordinal-ordered `NotificationAudience` wire names (index = Cap'n Proto ordinal).
 */
export const NOTIFICATION_AUDIENCES = ["operational", "patron", "account"] as const;

/** Union of `NOTIFICATION_AUDIENCES` wire names. */
export type NotificationAudience = (typeof NOTIFICATION_AUDIENCES)[number];

/**
 * Lifecycle step of an alert, for services such as PagerDuty that open and
 * close incidents.
 *
 * Ordinal-ordered `NotificationAlertAction` wire names (index = Cap'n Proto ordinal).
 */
export const NOTIFICATION_ALERT_ACTIONS = ["none", "trigger", "resolve"] as const;

/** Union of `NOTIFICATION_ALERT_ACTIONS` wire names. */
export type NotificationAlertAction = (typeof NOTIFICATION_ALERT_ACTIONS)[number];

/**
 * Kind of destination a `Notifier` sends to.
 *
 * Ordinal-ordered `NotifyDestinationKind` wire names (index = Cap'n Proto ordinal).
 */
export const NOTIFY_DESTINATION_KINDS = ["channel", "personal"] as const;

/** Union of `NOTIFY_DESTINATION_KINDS` wire names. */
export type NotifyDestinationKind = (typeof NOTIFY_DESTINATION_KINDS)[number];

/**
 * How far a message, or one recipient's copy, got when `send` returned.
 *
 * Ordinal-ordered `NotifySendState` wire names (index = Cap'n Proto ordinal).
 */
export const NOTIFY_SEND_STATES = ["accepted", "delivered", "ambiguous", "deferred", "rejected"] as const;

/** Union of `NOTIFY_SEND_STATES` wire names. */
export type NotifySendState = (typeof NOTIFY_SEND_STATES)[number];

/**
 * What a service reported about a message after it was accepted.
 *
 * Ordinal-ordered `NotifyReportKind` wire names (index = Cap'n Proto ordinal).
 */
export const NOTIFY_REPORT_KINDS = ["delivered", "delayed", "bounced", "complaint"] as const;

/** Union of `NOTIFY_REPORT_KINDS` wire names. */
export type NotifyReportKind = (typeof NOTIFY_REPORT_KINDS)[number];

/**
 * How one deliverability check or piece of advice came out.
 *
 * Ordinal-ordered `NotifyCheckOutcome` wire names (index = Cap'n Proto ordinal).
 */
export const NOTIFY_CHECK_OUTCOMES = ["passed", "warning", "failed", "skipped"] as const;

/** Union of `NOTIFY_CHECK_OUTCOMES` wire names. */
export type NotifyCheckOutcome = (typeof NOTIFY_CHECK_OUTCOMES)[number];

/**
 * What a model does. A model has exactly one task, and the task fixes the
 * shape of `AiRunParams.input` and of the reply.
 *
 * Ordinal-ordered `AiTask` wire names (index = Cap'n Proto ordinal).
 */
export const AI_TASKS = ["textEmbeddings", "speechToText"] as const;

/** Union of `AI_TASKS` wire names. */
export type AiTask = (typeof AI_TASKS)[number];

/**
 * What a text is to an embedding model. Some models embed a search query
 * differently from the documents it is matched against.
 *
 * Ordinal-ordered `AiTextRole` wire names (index = Cap'n Proto ordinal).
 */
export const AI_TEXT_ROLES = ["document", "query"] as const;

/** Union of `AI_TEXT_ROLES` wire names. */
export type AiTextRole = (typeof AI_TEXT_ROLES)[number];

/**
 * What an `ACTIVITY` entry or change is about. Each kind belongs to one
 * consent scope.
 *
 * Ordinal-ordered `ActivityKind` wire names (index = Cap'n Proto ordinal).
 */
export const ACTIVITY_KINDS = ["wish", "follow", "progress", "readingStatus", "rating", "review"] as const;

/** Union of `ACTIVITY_KINDS` wire names. */
export type ActivityKind = (typeof ACTIVITY_KINDS)[number];

/**
 * What a follow follows.
 *
 * Ordinal-ordered `ActivityFollowKind` wire names (index = Cap'n Proto ordinal).
 */
export const ACTIVITY_FOLLOW_KINDS = ["series", "person"] as const;

/** Union of `ACTIVITY_FOLLOW_KINDS` wire names. */
export type ActivityFollowKind = (typeof ACTIVITY_FOLLOW_KINDS)[number];

/**
 * What came of a change.
 *
 * Ordinal-ordered `ActivityOutcome` wire names (index = Cap'n Proto ordinal).
 */
export const ACTIVITY_OUTCOMES = ["saved", "unchanged", "outdated"] as const;

/** Union of `ACTIVITY_OUTCOMES` wire names. */
export type ActivityOutcome = (typeof ACTIVITY_OUTCOMES)[number];

/**
 * Whom a link code is for.
 *
 * Ordinal-ordered `LinkCodeKind` wire names (index = Cap'n Proto ordinal).
 */
export const LINK_CODE_KINDS = ["patron", "library"] as const;

/** Union of `LINK_CODE_KINDS` wire names. */
export type LinkCodeKind = (typeof LINK_CODE_KINDS)[number];

/**
 * What kind of grant the operator gave a guided setup (`ProvisionGrant`).
 *
 * Ordinal-ordered `ProvisionGrantKind` wire names (index = Cap'n Proto ordinal).
 */
export const PROVISION_GRANT_KINDS = ["none", "apiToken", "oauthAccessToken"] as const;

/** Union of `PROVISION_GRANT_KINDS` wire names. */
export type ProvisionGrantKind = (typeof PROVISION_GRANT_KINDS)[number];

/**
 * One of the three observability signals, as Cloudflare Workers
 * Observability separates them.
 *
 * Ordinal-ordered `ObservabilitySignal` wire names (index = Cap'n Proto ordinal).
 */
export const OBSERVABILITY_SIGNALS = ["logs", "traces", "metrics", "dataPoints", "tail"] as const;

/** Union of `OBSERVABILITY_SIGNALS` wire names. */
export type ObservabilitySignal = (typeof OBSERVABILITY_SIGNALS)[number];

/**
 * How `ObservabilityBatch.body` is encoded.
 *
 * Ordinal-ordered `ObservabilityEncoding` wire names (index = Cap'n Proto ordinal).
 */
export const OBSERVABILITY_ENCODINGS = ["otlpJson", "otlpProtobuf", "records"] as const;

/** Union of `OBSERVABILITY_ENCODINGS` wire names. */
export type ObservabilityEncoding = (typeof OBSERVABILITY_ENCODINGS)[number];

/**
 * Aggregation temporality of the sums and histograms in a metrics batch.
 *
 * Ordinal-ordered `MetricsTemporality` wire names (index = Cap'n Proto ordinal).
 */
export const METRICS_TEMPORALITYS = ["cumulative", "delta"] as const;

/** Union of `METRICS_TEMPORALITYS` wire names. */
export type MetricsTemporality = (typeof METRICS_TEMPORALITYS)[number];

/**
 * Whether the account holder marked a title finished on the store.
 *
 * Ordinal-ordered `FinishedState` wire names (index = Cap'n Proto ordinal).
 */
export const FINISHED_STATES = ["unknown", "unfinished", "finished"] as const;

/** Union of `FINISHED_STATES` wire names. */
export type FinishedState = (typeof FINISHED_STATES)[number];

/**
 * What happened to one change of `ContentSource.writePersonalState`.
 *
 * Ordinal-ordered `PersonalWriteStatus` wire names (index = Cap'n Proto ordinal).
 */
export const PERSONAL_WRITE_STATUSS = ["unknown", "applied", "refused", "failed"] as const;

/** Union of `PERSONAL_WRITE_STATUSS` wire names. */
export type PersonalWriteStatus = (typeof PERSONAL_WRITE_STATUSS)[number];

/**
 * What a name of the library's books is the name of.
 *
 * Ordinal-ordered `LibraryNameKind` wire names (index = Cap'n Proto ordinal).
 */
export const LIBRARY_NAME_KINDS = ["series", "author", "narrator"] as const;

/** Union of `LIBRARY_NAME_KINDS` wire names. */
export type LibraryNameKind = (typeof LIBRARY_NAME_KINDS)[number];

/**
 * How far the download of an edition is. A download just asked for shows once
 * its account's pace lets it start; until then the edition keeps the state of
 * the attempt before, or has none.
 *
 * Ordinal-ordered `DownloadState` wire names (index = Cap'n Proto ordinal).
 */
export const DOWNLOAD_STATES = ["queued", "downloading", "acquired", "failed"] as const;

/** Union of `DOWNLOAD_STATES` wire names. */
export type DownloadState = (typeof DOWNLOAD_STATES)[number];

/**
 * Which downloads `Library.downloads` answers.
 *
 * Ordinal-ordered `DownloadFilter` wire names (index = Cap'n Proto ordinal).
 */
export const DOWNLOAD_FILTERS = ["all", "queued", "downloading", "acquired", "failed"] as const;

/** Union of `DOWNLOAD_FILTERS` wire names. */
export type DownloadFilter = (typeof DOWNLOAD_FILTERS)[number];

/**
 * What came of asking for a download.
 *
 * Ordinal-ordered `DownloadAskOutcome` wire names (index = Cap'n Proto ordinal).
 */
export const DOWNLOAD_ASK_OUTCOMES = ["queued", "unchanged"] as const;

/** Union of `DOWNLOAD_ASK_OUTCOMES` wire names. */
export type DownloadAskOutcome = (typeof DOWNLOAD_ASK_OUTCOMES)[number];

/**
 * Universal database cell/parameter domain. Engine-native arrays, enums,
 * unsigned integers, and JSON text sentinels are not baseline ABI values.
 *
 * Ordinal-ordered `DbType` wire names (index = Cap'n Proto ordinal).
 */
export const DB_TYPES = ["unspecified", "bool", "int64", "float64", "text", "bytes"] as const;

/** Union of `DB_TYPES` wire names. */
export type DbType = (typeof DB_TYPES)[number];

/**
 * How the host classifies a statement for result handling.
 *
 * Ordinal-ordered `DbStatementKind` wire names (index = Cap'n Proto ordinal).
 */
export const DB_STATEMENT_KINDS = ["execute", "select", "returning"] as const;

/** Union of `DB_STATEMENT_KINDS` wire names. */
export type DbStatementKind = (typeof DB_STATEMENT_KINDS)[number];

/**
 * Which part of a statement's outcome the caller wants back.
 *
 * Ordinal-ordered `DbResultSelection` wire names (index = Cap'n Proto ordinal).
 */
export const DB_RESULT_SELECTIONS = ["discard", "affectedRows", "rows"] as const;

/** Union of `DB_RESULT_SELECTIONS` wire names. */
export type DbResultSelection = (typeof DB_RESULT_SELECTIONS)[number];

/**
 * Host → adapter execute. GuestDatabase stays ExecuteRequest-only.
 *
 * Ordinal-ordered `IsolationReq` wire names (index = Cap'n Proto ordinal).
 */
export const ISOLATION_REQS = ["atomicBatch", "nestedSavepoint", "consistentSnapshot"] as const;

/** Union of `ISOLATION_REQS` wire names. */
export type IsolationReq = (typeof ISOLATION_REQS)[number];

/**
 * Resolved BookclerkSQL column type after type checking.
 *
 * Ordinal-ordered `ResolvedSqlType` wire names (index = Cap'n Proto ordinal).
 */
export const RESOLVED_SQL_TYPES = ["integer", "real", "text", "blob", "boolean", "null"] as const;

/** Union of `RESOLVED_SQL_TYPES` wire names. */
export type ResolvedSqlType = (typeof RESOLVED_SQL_TYPES)[number];

/**
 * INTEGER `+` `-` `*` `abs` site lowered to overflow -> NULL.
 *
 * Ordinal-ordered `IntegerArithKind` wire names (index = Cap'n Proto ordinal).
 */
export const INTEGER_ARITH_KINDS = ["add", "sub", "mul", "abs"] as const;

/** Union of `INTEGER_ARITH_KINDS` wire names. */
export type IntegerArithKind = (typeof INTEGER_ARITH_KINDS)[number];
