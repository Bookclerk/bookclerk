"""GENERATED FILE - do not edit. Run `python3 scripts/gen-plugin-abi.py --write` after changing crates/bookclerk-plugin-abi/schema/plugin.capnp.

Python projection of the product ABI constants and enum ordinal tables
declared in ``crates/bookclerk-plugin-abi/schema/plugin.capnp``.
"""

from __future__ import annotations

PRODUCT_API_VERSION: int = 3
"""Product ABI version (`plugin.toml` `api_version` / `describe().apiVersion`)."""

MAX_SCALAR_BYTES: int = 262144
"""Maximum decoded size of an ordinary RPC scalar value (not a stream window)."""

MAX_STREAM_WINDOW_BYTES: int = 1048576
"""Maximum bytes returned by one `ByteSource.pull` (flow-control window)."""

MAX_LIST_PAGE: int = 256
"""Maximum objects in one `Destination.list` page."""

MAX_BATCH_KEYS: int = 256
"""Maximum keys or key pairs in one `Destination.moveMany`, `deleteMany` or
`headMany` call, and maximum outcomes in one reply.
"""

MAX_CHANGES_PAGE: int = 256
"""Maximum changes in one `Destination.changes` page."""

MAX_CHANGES_CURSOR_BYTES: int = 4096
"""Maximum bytes of a `Destination.changes` cursor."""

MAX_CHECKPOINT_BYTES: int = 65536
"""Maximum job / event checkpoint payload size (bytes)."""

MAX_SCAN_PAGE_BOOKS: int = 500
"""Maximum titles, and separately removed product ids, in one `ScanPage`."""

MAX_SCAN_CURSOR_BYTES: int = 4096
"""Maximum bytes of a scan cursor or sync token."""

MAX_PERSONAL_STATE_BATCH: int = 50
"""Maximum store product ids in one `ContentSource.readPersonalState` call,
changes in one `writePersonalState` call, and entries or outcomes in one
reply to either.
"""

MAX_REVIEW_TITLE_BYTES: int = 256
"""Maximum bytes of a patron's review title (`PersonalStateEntry.reviewTitle`)."""

MAX_REVIEW_TEXT_BYTES: int = 8192
"""Maximum bytes of a patron's review text (`PersonalStateEntry.reviewText`)."""

MAX_CUSTOMER_REVIEWS: int = 50
"""Most customer reviews one `listReviews` page may carry."""

MAX_CUSTOMER_REVIEW_TEXT_BYTES: int = 32768
"""Longest text of one customer review, in UTF-8 bytes."""

MAX_CUSTOMER_REVIEW_FIELD_BYTES: int = 512
"""Longest id, headline, writer's name or date of one customer review, in
UTF-8 bytes.
"""

MAX_PERSONAL_TITLE_IDENTIFIERS: int = 16
"""Maximum identifiers on one `PersonalTitleRef`."""

MAX_PERSONAL_STORE_REF_BYTES: int = 256
"""Maximum bytes of a store's own reference for a title
(`PersonalStateEntry.storeRef`, `PersonalTitleRef.storeRef`).
"""

MAX_WANTED_TITLES: int = 50
"""Maximum titles on one page of `ContentSource.listWantedTitles`."""

MAX_WANTED_TITLE_BYTES: int = 2048
"""Maximum bytes of a wanted title's name, and of its cover URL."""

MAX_WANTED_TITLE_AUTHORS: int = 16
"""Maximum authors on one `WantedTitle`."""

MAX_WANTED_TITLE_AUTHOR_BYTES: int = 256
"""Maximum bytes of one author's name on a `WantedTitle`."""

MAX_REFRESHED_CREDENTIAL_BYTES: int = 65536
"""Maximum bytes of refreshed credentials a storefront hands back
(`ScanPage.refreshedCredentials`, `PlainFetch.refreshedCredentials`,
`QualityOffersResult.refreshedCredentials`,
`RefreshCredentialsResult.refreshedCredentials`).
"""

MAX_EVENT_CURSOR_BYTES: int = 512
"""Maximum bytes of an `EventReadRequest.after` / `EventReadPage.cursor`."""

MAX_IDENTIFIER_BYTES: int = 64
"""Maximum plugin / account identifier length (bytes)."""

MAX_EXTERNAL_ID_BYTES: int = 193
"""Maximum length (bytes) of an `Identifier.value` in the replies the host
checks (`MetadataEditions`, `WantedTitles`): a source id's 64-byte label,
a colon and 128 bytes of value.
"""

MAX_CRON_BYTES: int = 128
"""Maximum `[triggers] crons` source length (bytes), as in `ScheduledController.cron`."""

MAX_CONFIG_PAYLOAD_BYTES: int = 65536
"""Maximum granted config payload size (bytes)."""

MAX_EVENT_PAYLOAD_BYTES: int = 65536
"""Maximum decoded size of a domain-event scalar payload (not a stream)."""

MAX_KV_VALUE_BYTES: int = 1048576
"""Largest `KvNamespace` value in bytes; a `[[kv_namespaces]]` row may lower
its own cap but never raise it past this.
"""

MAX_FETCHED_FILES: int = 512
"""Most files in one `PlainFetch.files` list; the host refuses more."""

MAX_FETCH_KEY_BYTES: int = 64
"""Longest `FetchedStream.key` / `FetchResume.key`, in bytes."""

MAX_FETCH_VALIDATOR_BYTES: int = 256
"""Longest `FetchedStream.validator` / `FetchResume.validator`, in bytes."""

MAX_DOWNLOAD_URLS: int = 32
"""Most URLs in one `MediaDownloader.downloadMedia` call."""

MAX_IMAGE_BYTES: int = 10485760
"""Largest image body `MediaDownloader.downloadMedia` may return for one URL
(`media = image`).
"""

MAX_AUDIO_BYTES: int = 33554432
"""Largest audio body `MediaDownloader.downloadMedia` may return for one URL
(`media = audio`): a storefront's sample of up to ten minutes at a store's
own bitrate.
"""

MAX_DOWNLOAD_HEADER_BYTES: int = 1024
"""Longest cache header value, in bytes, `MediaDownloader.downloadMedia` carries in
either direction (a condition the host sends, a header the server sent).
The host ignores a longer header the fetcher returns.
"""

MAX_METADATA_FILE_BYTES: int = 262144
"""Largest metadata file `MetadataFiles.parse` reads and `MetadataFiles.render`
returns. The host skips a larger sidecar before any plugin sees it.
"""

MAX_METADATA_FILE_DESCRIPTION_BYTES: int = 65536
"""Longest description a `MetadataFileRecord` carries, in UTF-8 bytes."""

MAX_METADATA_FILE_TEXT_BYTES: int = 1024
"""Longest other text value in a `MetadataFileRecord` (a title, a name, a
genre, a chapter title), in UTF-8 bytes.
"""

MAX_METADATA_FILE_LIST_ENTRIES: int = 256
"""Most entries in each list of a `MetadataFileRecord` other than chapters
(credits, genres, tags, identifiers, series).
"""

MAX_METADATA_FILE_CHAPTERS: int = 2000
"""Most chapters in a `MetadataFileRecord`."""

MAX_NOTIFICATION_TITLE_BYTES: int = 256
"""Longest `NotificationMessage.title` and `NotificationField` name, in UTF-8
bytes.
"""

MAX_NOTIFICATION_TEXT_BYTES: int = 16384
"""Longest `NotificationMessage.text` or `markdown`, in UTF-8 bytes."""

MAX_NOTIFICATION_HTML_BYTES: int = 65536
"""Longest `NotificationMessage.html`, in UTF-8 bytes."""

MAX_NOTIFICATION_FIELDS: int = 25
"""Most `NotificationField`s on one message or raise."""

MAX_NOTIFICATION_FIELD_BYTES: int = 1024
"""Longest `NotificationField.value`, link, group key or alert key, in UTF-8
bytes.
"""

MAX_NOTIFIER_ADDRESS_BYTES: int = 4096
"""Longest destination address document (`addressJson`), in UTF-8 bytes."""

MAX_MESSAGE_THEME_LOGO_BYTES: int = 32768
"""Largest `MessageThemeLogo.png`, in bytes."""

MAX_NOTIFY_RECIPIENTS: int = 50
"""Most `NotifyRecipientResult`s one `Notifier.send` answers, and most
recipient keys `NotifySendParams.recipients` names.
"""

MAX_NOTIFY_RECIPIENT_KEY_BYTES: int = 64
"""Longest recipient key, in bytes."""

MAX_NOTIFY_CODE_BYTES: int = 32
"""Longest diagnostic code (`550 5.1.1`), in bytes."""

MAX_NOTIFY_REPORTS: int = 100
"""Most `NotifyDeliveryReport`s one `NotificationRaiser.report` takes."""

MAX_DELIVERABILITY_CHECKS: int = 8
"""Most `NotifyDeliverabilityCheck`s one deliverability report lists."""

MAX_DELIVERABILITY_ADVICE: int = 32
"""Most `NotifyDeliverabilityAdvice` entries one deliverability report lists."""

DELIVERABILITY_CHECK_DEADLINE_MS: int = 120000
"""Longest `Notifier.checkDeliverability` may run, in milliseconds: checkers
that read a delivered message need time for it to arrive.
"""

MAX_OBSERVABILITY_BATCH_BYTES: int = 491520
"""Largest `ObservabilityBatch.body` the host sends, in bytes (480 KiB); a
destination may declare a smaller `[observability] max_batch_bytes`. The
call that carries it, envelope included, stays under the 512 KiB a call to
a workerd guest may hold.
"""

OBSERVABILITY_CALL_DEADLINE_MS: int = 30000
"""Longest one `ObservabilityDestination` handler call may run, in
milliseconds; a call past it is cancelled and its batch retried.
"""

MAX_OBSERVABILITY_MESSAGE_BYTES: int = 1024
"""Longest message in an `ObservabilityOutcome`, in UTF-8 bytes; the host
keeps the first this many.
"""

MAX_OBSERVABILITY_RETRY_AFTER_MS: int = 300000
"""Longest wait an `ObservabilityOutcome.retry` may ask for, in milliseconds;
a longer `retryAfterMs` is cut to it.
"""

MAX_OBSERVABILITY_QUERY_SQL_BYTES: int = 16384
"""Largest `ObservabilityQuery.sql`, in UTF-8 bytes."""

MAX_OBSERVABILITY_QUERY_ROWS: int = 10000
"""Most rows one `ObservabilityDestination.query` answer carries."""

MAX_OBSERVABILITY_QUERY_REPLY_BYTES: int = 491520
"""Largest `ObservabilityRows.rows`, in bytes (480 KiB), so the answer
fits the 512 KiB a call to a workerd guest may hold; a store cuts the
rows to fit and sets `truncated`.
"""

MAX_OBSERVABILITY_QUERY_COLUMNS: int = 256
"""Most columns one `ObservabilityDestination.query` answer carries."""

MAX_OBSERVABILITY_HOT_ROWS_BYTES: int = 40960
"""Largest `ObservabilityHotRows` answer: its tables' Parquet bytes and its
`skipKeys` together (40 KiB), so one answer fits a 64 KiB node queue
message once base64-encoded. A store whose recent rows are larger pages
them out instead and answers `pagedOut`.
"""

MAX_OBSERVABILITY_HOT_SKIP_KEYS: int = 16
"""Most keys in one `ObservabilityHotRows.skipKeys`; a store with more files
in flight pages out instead.
"""

MAX_OBSERVABILITY_QUERY_EXTRA_TABLES: int = 96
"""Most `ObservabilityQuery.extraRows` entries (32 stores, three tables
each).
"""

MAX_OBSERVABILITY_QUERY_SKIP_KEYS: int = 512
"""Most `ObservabilityQuery.skipKeys` (32 stores' `skipKeys`)."""

MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS: int = 512
"""Most `ObservabilityQuery.pagedOutKeys` (32 stores' `pagedOutFiles`), and
so most `ObservabilityRows.omittedKeys`.
"""

MAX_DATA_POINT_BLOBS: int = 20
"""Most blobs one `DataPoint` carries (Workers Analytics Engine's limit)."""

MAX_DATA_POINT_DOUBLES: int = 20
"""Most doubles one `DataPoint` carries (Workers Analytics Engine's limit)."""

MAX_DATA_POINT_INDEXES: int = 1
"""Most indexes one `DataPoint` carries (Workers Analytics Engine's limit)."""

MAX_DATA_POINT_BLOB_BYTES: int = 16384
"""Largest total size of one `DataPoint`'s blobs, in bytes (16 KiB)."""

MAX_DATA_POINT_INDEX_BYTES: int = 96
"""Largest `DataPoint` index, in bytes."""

ACTIVITY_CALLS_PER_MINUTE: int = 120
"""Most `Activity` calls (lookups and changes together) one plugin session may
make in a minute; later calls answer `rate_limited`.
"""

PATRON_CALLS_PER_MINUTE: int = 60
"""Most `Patrons` calls one plugin session may make in a minute; later calls
answer `rate_limited`.
"""

MAX_ACTIVITY_PAGE: int = 200
"""Most entries in one `ActivityPage` or `PatronPage`; also what a `limit` of 0
asks for.
"""

MAX_ACTIVITY_CURSOR_BYTES: int = 512
"""Longest cursor of an `ActivityPage` or `PatronPage`, in UTF-8 bytes."""

MAX_ACTIVITY_ID_BYTES: int = 256
"""Longest book, series or person identifier in an `Activity` call, in UTF-8
bytes.
"""

MAX_WISH_TEXT_BYTES: int = 1024
"""Longest `WishAdd.title` or `WishAdd.authors`, in UTF-8 bytes."""

MAX_PATRON_EXTERNAL_ID_BYTES: int = 256
"""Longest `PatronLinkParams.externalId`, in UTF-8 bytes."""

MAX_PATRON_LINK_LABEL_BYTES: int = 128
"""Longest `PatronLinkParams.label`, in UTF-8 bytes."""

LINK_CODE_CHARS: int = 8
"""Characters of a link code (`[link_codes]`), in Crockford's base 32 and
without the hyphen the web app shows in the middle.
"""

LINK_CODE_LIFETIME_MS: int = 600000
"""How long a link code works, in milliseconds (ten minutes)."""

LIBRARY_CALLS_PER_MINUTE: int = 120
"""Most `Library` calls one plugin session may make in a minute; later calls
answer `rate_limited`.
"""

DISCOVER_CALLS_PER_MINUTE: int = 20
"""Most `Discover` calls one plugin session may make in a minute; later calls
answer `rate_limited`. Lower than the others because a search asks the
stores.
"""

MAX_STORE_BOOK_PAGE: int = 48
"""Most books in one `StoreBookPage`; also what a `limit` of 0 asks for."""

MAX_SEARCH_TEXT_BYTES: int = 256
"""Longest `BookSearch.query` or `StoreSearch.query`, in UTF-8 bytes."""

MAX_FINGERPRINT_FILES: int = 2000
"""Most audio files in one `FingerprintedCopy`. A copy in more files is left
out of the listing.
"""

MAX_FINGERPRINT_READ_BYTES: int = 131072
"""Most bytes one `Library.fingerprint` call answers."""

MAX_DATA_POINTS_PER_INVOCATION: int = 250
"""Most data points one invocation may write across all its
`MetricsDataset` bindings; later writes answer `limit_exceeded`.
"""

DATA_POINTS_PER_MINUTE: int = 1000
"""Most data points a plugin instance keeps in a minute before the host
samples them (equitably per index, each kept point weighted by its
sample interval, as Workers Analytics Engine does).
"""

MAX_DATASET_SERIES: int = 1000
"""Most distinct blob combinations one dataset keeps per metrics interval;
further combinations fold into one series marked
`otel.metric.overflow = true`.
"""

OBSERVABILITY_EXTRA_ROWS_REFUSED: str = "extraRows"
"""How a store's `invalid_params` message starts when it cannot read the
`ObservabilityQuery.extraRows` another replica handed over; the host
then asks again without them and names those replicas partial.
"""

OBSERVABILITY_HOT_ROWS_AFTER: str = "after:"
"""The `ObservabilityHotRows.skipKeys` prefix that names files a replica
writes after it answered: `after:<writer as 16 hex digits>-<sequence>`
skips that writer's files with this sequence or a later one. In
`ObservabilityPagedOutFiles.keys` it names the same files as the ones the
replica wrote its rows to.
"""

OBSERVABILITY_DATA_POINT_EVENT: str = "bookclerk.data_point"
"""The event name of every log record in a `dataPoints` batch: one record
is one custom data point, its time the point's, its attributes
`bookclerk.plugin`, `bookclerk.dataset`, `index1`, `blob1` onwards,
`double1` onwards and `_sample_interval`.
"""

MAX_GENRE_LABELS: int = 64
"""Most `GenreLabel` paths one title record carries; the host keeps the first
this many.
"""

MAX_GENRE_LABEL_PIECES: int = 8
"""Most pieces one `GenreLabel` path holds; the host keeps the broadest this
many.
"""

MAX_GENRE_LABEL_PIECE_BYTES: int = 256
"""Longest `GenreLabelPiece.name` or `sourceId`, in UTF-8 bytes; the host
drops a longer piece.
"""

MAX_AI_MODEL_NAME_BYTES: int = 192
"""Longest `AiModel.name`, in UTF-8 bytes (`@<plugin id>/<model id>`)."""

MAX_AI_MODELS: int = 64
"""Most models one `AiModels.models` reply lists."""

MAX_AI_EMBED_TEXTS: int = 64
"""Most texts in one `AiTextEmbeddingsInput`."""

MAX_AI_EMBED_TEXT_BYTES: int = 16384
"""Longest text in an `AiTextEmbeddingsInput`, in UTF-8 bytes."""

MAX_AI_EMBED_DIMENSIONS: int = 4096
"""Most numbers in one embedding vector."""

MAX_AI_LANGUAGES: int = 64
"""Most language tags on one `AiModel`."""

AI_SPEECH_SAMPLE_RATE_HZ: int = 16000
"""Samples per second of the audio in an `AiSpeechToTextInput`."""

MAX_AI_SPEECH_AUDIO_BYTES: int = 1920000
"""Longest audio in one `AiSpeechToTextInput`, in bytes: 60 seconds of
16-bit samples at `aiSpeechSampleRateHz`.
"""

MAX_AI_SPEECH_HINTS: int = 64
"""Most hints in one `AiSpeechToTextInput`."""

MAX_AI_SPEECH_HINT_BYTES: int = 128
"""Longest hint in an `AiSpeechToTextInput`, in UTF-8 bytes."""

MAX_AI_SPEECH_TEXT_BYTES: int = 16384
"""Longest `AiSpeechToTextOutput.text`, in UTF-8 bytes."""

MAX_AI_SPEECH_WORDS: int = 1024
"""Most words in one `AiSpeechToTextOutput`."""

MAX_AI_SPEECH_WORD_BYTES: int = 128
"""Longest `AiSpeechWord.text`, in UTF-8 bytes."""

MAX_METADATA_AUDIO_FILES: int = 4096
"""Most entries in `MetadataFileRenderParams.audioFiles`."""

MAX_KV_KEY_BYTES: int = 512
"""Longest `KvNamespace` key in UTF-8 bytes."""

MAX_SOCKET_FRAME_BYTES: int = 262144
"""Largest WebSocket message, text or binary, that `Sockets.send` accepts or
`SocketHandler.message` delivers.
"""

MAX_SOCKET_ATTACHMENT_BYTES: int = 2048
"""Largest per-socket attachment the host keeps for a sleeping guest."""

MAX_SOCKETS_PER_INSTANCE: int = 8
"""Most host-brokered sockets one plugin instance may hold open at once."""

MAX_ORIGIN_SOCKETS_PER_INSTANCE: int = 256
"""Most sockets into the library (accepted `Origin.connect` upgrades) one
relay ingress instance may hold at once, apart from `maxSocketsPerInstance`:
the host holds them in process, not in the socket broker.
"""

MAX_SOCKET_AUTO_RESPONSES: int = 4
"""Most heartbeat pairs one `Sockets.connect` may declare."""

MAX_SOCKET_AUTO_RESPONSE_BYTES: int = 256
"""Largest heartbeat request or response frame, in bytes."""

MIN_SOCKET_HEARTBEAT_MS: int = 1000
"""Shortest `SocketHeartbeat.intervalMs`, in milliseconds (one second)."""

MAX_SOCKET_HEARTBEAT_MS: int = 3600000
"""Longest `SocketHeartbeat.intervalMs`, in milliseconds (one hour)."""

MAX_SOCKET_HEARTBEAT_MATCHES: int = 4
"""Most matchers in `SocketHeartbeat.acks`, and separately in its `requests`."""

MAX_SOCKET_TRUST_ANCHORS: int = 4
"""Most trust anchors one `tls://` `Sockets.connect` may supply."""

MAX_SOCKET_TRUST_ANCHOR_BYTES: int = 8192
"""Largest DER certificate in `SocketConnectRequest.trustAnchors`, in bytes."""

MAX_SOCKET_SERVER_NAME_BYTES: int = 253
"""Longest `SocketConnectRequest.serverName`, in bytes (a DNS name's limit)."""

MAX_SOCKET_URL_BYTES: int = 2048
"""Longest `SocketConnectRequest.url`, in bytes."""

MAX_SOCKET_HEADERS: int = 16
"""Most request headers, and separately subprotocols, on one `Sockets.connect`."""

MAX_ORIGIN_HEADERS: int = 128
"""Most header fields on one `Origin.fetch` request, and separately on its
response.
"""

MAX_ORIGIN_HEADER_BYTES: int = 65536
"""Largest total UTF-8 bytes of header names and values on one `Origin.fetch`
request, and separately on its response.
"""

MAX_ORIGIN_TARGET_BYTES: int = 8192
"""Longest `OriginRequest.target` (path and query), in bytes."""

MAX_INGRESS_ORIGIN_BYTES: int = 253
"""Longest `IngressStarted.origin`, in bytes."""

MAX_ORIGIN_REFUSAL_BODY_BYTES: int = 65536
"""Largest body of an `OriginRefusal` (the library's answer to a WebSocket
upgrade it did not accept), in bytes; a longer body is cut to this.
"""

MAX_WEBHOOK_PULL_BATCH: int = 100
"""Most deliveries one `Webhooks.pull` returns."""

MAX_WEBHOOK_LEASE_ID_BYTES: int = 128
"""Longest `WebhookDelivery.leaseId`, in bytes."""

MAX_WEBHOOK_VISIBILITY_MS: int = 43200000
"""Longest `Webhooks.pull` visibility timeout, in milliseconds (12 hours)."""

MAX_WEBHOOK_BODY_BYTES: int = 1048576
"""Largest stored webhook request body, in bytes (1 MiB); a `[[webhooks]]`
row may lower its own cap but never raise it past this.
"""

MAX_SIGN_IN_PATH_BYTES: int = 256
"""Longest `SignInOffer.path`, in bytes."""

MAX_SIGN_IN_TARGET_BYTES: int = 8192
"""Longest `SignInRequest.target` (path and query), in bytes."""

MAX_SIGN_IN_HEADERS: int = 64
"""Most header fields on one `SignInRequest`, and separately on its
`SignInResponse`.
"""

MAX_SIGN_IN_HEADER_BYTES: int = 32768
"""Largest total UTF-8 bytes of header names and values on one
`SignInRequest`, and separately on its `SignInResponse`.
"""

MAX_SIGN_IN_REQUEST_BODY_BYTES: int = 1048576
"""Largest `SignInRequest.body` the host forwards, in bytes (1 MiB); a longer
browser request is refused with `413` before the guest sees it.
"""

MAX_SIGN_IN_RESPONSE_BODY_BYTES: int = 8388608
"""Largest `SignInResponse.body` the host serves, in bytes (8 MiB); a longer
answer is refused with `502`.
"""

MAX_SIGN_IN_FORM_FIELDS: int = 16
"""Most fields on one `SignInForm`."""

MAX_SIGN_IN_FIELD_OPTIONS: int = 64
"""Most options on one `SignInField`."""

MAX_SIGN_IN_FORM_TEXT_BYTES: int = 1024
"""Longest text on one `SignInForm` (each label, message, name and value), in
bytes.
"""

MAX_WEBHOOK_HEADERS: int = 16
"""Most request headers a `[[webhooks]]` row keeps; a delivery also carries
`content-type`, so it holds at most one more.
"""

MAX_WEBHOOK_NAME_BYTES: int = 32
"""Longest `[[webhooks]]` name, in bytes."""

MAX_WEBHOOK_HEADER_VALUE_BYTES: int = 8192
"""Longest kept request header value, in bytes."""

MAX_WEBHOOK_RESPONSE_BYTES: int = 262144
"""Largest `WebhookResponse.body`, in bytes."""

MAX_WEBHOOK_RESPONSE_MS: int = 10000
"""Longest a `[[webhooks]]` row may give its plugin to answer a request, in
milliseconds.
"""

MAX_PROVISION_TOKEN_BYTES: int = 4096
"""Longest `ProvisionGrant.token`, in bytes."""

MAX_PROVISION_SECRET_BYTES: int = 1024
"""Longest `ProvisionedSecret.value`, in bytes."""

MAX_PROVISION_SECRETS: int = 16
"""Most credentials one `Provisioned` returns."""

MAX_PROVISION_SETTINGS_BYTES: int = 16384
"""Largest `Provisioned.settingsJson` and `ProvisionRequest.inputsJson`, in
bytes.
"""

MAX_PROVISION_SUMMARY_LINES: int = 8
"""Most lines in `Provisioned.summary`."""

MAX_PROVISION_SUMMARY_LINE_BYTES: int = 200
"""Longest line of `Provisioned.summary`, in bytes."""

MAX_KV_METADATA_BYTES: int = 1024
"""Largest `KvNamespace` metadata JSON text in bytes."""

MAX_NETWORK_GRANT_ENTRIES: int = 256
"""Most entries in each list of a `NetworkGrant` (fetch hosts, TCP
destinations, network settings).
"""

MAX_HOST_ENV_VALUE_BYTES: int = 8192
"""Longest `Bindings.hostEnv` value, in bytes; a longer variable is left out."""

MAX_HOST_FILE_BYTES: int = 16384
"""Longest `Bindings.hostFiles` file, in bytes; a larger file is left out."""

MAX_HOST_FILES_TOTAL_BYTES: int = 32768
"""Most bytes of all `Bindings.hostFiles` contents together; files past it
are left out.
"""

MAX_HOST_FILE_ENTRIES: int = 64
"""Most entries in `Bindings.hostFiles`."""

MAX_SUBSCRIPTION_CHANNEL_BYTES: int = 32
"""Longest database subscription channel name (`DbCommitNotice.channel`,
`subscribe` channels), in bytes.
"""

MAX_SUBSCRIPTION_CHANNELS: int = 16
"""Most channels one `AdapterDatabaseSession.subscribe` names."""

MAX_COMMIT_NOTICES_PER_REQUEST: int = 16
"""Most `commitNotices` on one `AdapterExecuteRequest`."""

MAX_TXN_LOCKS_PER_REQUEST: int = 16
"""Most `locks` (and most `skipLockedStatements`) on one
`AdapterExecuteRequest`.
"""

MAX_TXN_LOCK_NAME_BYTES: int = 64
"""Longest transaction lock name (`AdapterExecuteRequest.locks`), in bytes."""

MAX_NOTIFICATION_WAIT_MS: int = 30000
"""Longest wait one `AdapterDatabaseSession.awaitNotifications` may ask for,
in milliseconds; a longer `waitMs` is shortened to this.
"""

MAX_METADATA_EDITION_IDS: int = 50
"""Most identifiers one `MetadataProvider.editions` call asks about."""

MAX_METADATA_GROUP_EDITIONS: int = 64
"""Most editions one `MetadataEditionGroup` lists."""

MAX_METADATA_GROUP_IDENTIFIERS: int = 512
"""Most identifiers in one `MetadataEditionGroup.workIdentifiers` or
`otherIdentifiers`.
"""

MAX_PASSAGE_IDS: int = 64
"""Most identifiers one `MetadataProvider.passages` call sends: the identifiers
of one work's editions and of the work itself.
"""

MAX_PASSAGE_LANGUAGES: int = 8
"""Most language tags one `MetadataProvider.passages` call asks for."""

MAX_PASSAGES: int = 8
"""Most passages one `MetadataProvider.passages` reply carries."""

MAX_PASSAGE_BYTES: int = 65536
"""Longest passage text, in UTF-8 bytes."""

MAX_PASSAGE_FIELD_BYTES: int = 2048
"""Longest `MetadataPassage.sourceUrl`, `title` or `revision`, in UTF-8 bytes."""

MAX_PERSON_IDS: int = 16
"""Most `PersonId` entries one `MetadataProvider.person` call sends."""

MAX_PERSON_WORK_IDS: int = 32
"""Most work identifiers one `MetadataProvider.person` call sends."""

MAX_PERSON_LANGUAGES: int = 8
"""Most language tags one `MetadataProvider.person` call asks for."""

MAX_PERSON_ENTRIES: int = 8
"""Most biographies, and most pictures, one `MetadataProvider.person` reply
carries.
"""

MAX_BIOGRAPHY_BYTES: int = 32768
"""Longest biography text, in UTF-8 bytes."""

MAX_PERSON_FIELD_BYTES: int = 2048
"""Longest address, revision, title, name or credit in a
`MetadataProvider.person` call or reply, in UTF-8 bytes.
"""

MAX_PERSON_LABEL_BYTES: int = 128
"""Longest `PersonBiography.sourceName`, `PersonPicture.sourceName` and
`PersonPicture.licence`, in UTF-8 bytes.
"""

MAX_PLUGIN_MIGRATION_OPS: int = 256
"""Maximum already-separated operations in one plugin-owned migration."""

MAX_PLUGIN_MIGRATION_TOTAL_OPS: int = 2048
"""Maximum already-separated operations across one `databaseMigrations` registration."""

MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES: int = 262144
"""Maximum aggregate UTF-8 bytes of plugin migration ids plus SQL in one `databaseMigrations` registration."""

FEATURE_SCALAR_LIMITS: str = "rpc.scalarLimits"
"""Guest honors scalar / stream-window / list-page caps (`rpc.scalarLimits`)."""

FEATURE_STREAMS: str = "rpc.streams"
"""Media moves through transferred `ByteRange` / `ByteSource` streams (`rpc.streams`)."""

FEATURE_STORAGE_COPY: str = "storage.copy"
"""Guest implements server-side `Destination.copy` (`storage.copy`)."""

FEATURE_STORAGE_MOVE: str = "storage.move"
"""Guest implements `Destination.move` (`storage.move`)."""

FEATURE_STORAGE_MOVE_MANY: str = "storage.moveMany"
"""Guest implements `Destination.moveMany` (`storage.moveMany`)."""

FEATURE_STORAGE_DELETE_IF_MATCH: str = "storage.deleteIfMatch"
"""Guest enforces object identity in the provider delete operation. One that
cannot tell until it asks the instance's service declares it and answers
`deleteIfMatch` with `unsupported` where the service does not enforce it.
"""

FEATURE_STORAGE_DELETE_MANY: str = "storage.deleteMany"
"""Guest implements `Destination.deleteMany` (`storage.deleteMany`)."""

FEATURE_STORAGE_HEAD_MANY: str = "storage.headMany"
"""Guest implements `Destination.headMany` (`storage.headMany`)."""

FEATURE_STORAGE_CONDITIONAL_WRITE: str = "storage.conditionalWrite"
"""Guest enforces `WriteOptions.ifMatch` / `ifNoneMatch` (`storage.conditionalWrite`)."""

FEATURE_STORAGE_CHECKED_WRITE: str = "storage.checkedWrite"
"""Guest enforces `WriteOptions.ifMatch` / `ifNoneMatch` by writing, then
checking and withdrawing its write when another got in first
(`storage.checkedWrite`); a reader may briefly see the losing write.
"""

FEATURE_STORAGE_CHANGES: str = "storage.changes"
"""Guest implements `Destination.changes` (`storage.changes`)."""

FEATURE_STORAGE_TRANSLATE_KEYS: str = "storage.translateKeys"
"""Guest implements `Destination.translateKeys` (`storage.translateKeys`)."""

FEATURE_STORAGE_CONDITIONED_MOVE: str = "storage.conditionedMove"
"""Guest enforces `MoveOptions.ifSourceMatch` on `Destination.move` itself:
it moves only the listed object and refuses a changed source with
`conflict` (`storage.conditionedMove`). Where it cannot rename atomically
it may copy the listed bytes to the target, keep the source and still
answer `conflict`, so a caller must expect a published target after a
conflict. Without it a host that needs the guarantee copies and then
calls `deleteIfMatch`.
"""

OBJECT_CHANGE_KINDS: tuple[str, ...] = ("changed", "upserted", "removed")
"""What happened to an object in a change feed. Unknown codes are kept and
treated as `changed`.

Ordinal-ordered ``ObjectChangeKind`` wire names (index = Cap'n Proto ordinal).
"""

SETTING_NETWORK_KINDS: tuple[str, ...] = ("fetch", "tcp")
"""How a setting's destination is reached.

Ordinal-ordered ``SettingNetworkKind`` wire names (index = Cap'n Proto ordinal).
"""

SETTING_GRANT_STATES: tuple[str, ...] = ("approved", "pending", "unset", "invalid")
"""Where a network setting's destination stands.

Ordinal-ordered ``SettingGrantState`` wire names (index = Cap'n Proto ordinal).
"""

PLUGIN_ERROR_CODES: tuple[str, ...] = ("invalid_params", "unauthorized", "forbidden", "not_found", "unavailable", "unsupported", "internal", "payload_too_large", "deadline_exceeded", "invalid_cursor", "cancelled", "conflict", "limit_exceeded", "rate_limited", "network_not_granted", "transaction_aborted", "outcome_unknown")
"""Stable `PluginError.code` strings. Unknown future codes are forwarded
as-is; SDKs surface them as a local `unknown` while keeping the raw wire
code.

Wire strings of ``PluginErrorCode`` in ordinal order (snake_case ``Text`` codes).
"""

ENTRYPOINTS: tuple[str, ...] = ("storefront", "storage", "databaseAdapter", "remoteLibrary", "cli", "oidc", "metadata", "mediaDownload", "metadataFiles", "notifier", "ingress", "ai", "provisioning", "observabilityDestination")
"""Named entrypoint a plugin exports (Cloudflare Workers named-entrypoint
analogue). Each value is a capability the host calls over RPC; triggers on
the default entrypoint (`event`, `job`) are declared separately.

Ordinal-ordered ``Entrypoint`` wire names (index = Cap'n Proto ordinal).
"""

PERSONAL_MATCHS: tuple[str, ...] = ("products", "identifiers")
"""How `readPersonalState` and `writePersonalState` name titles.

Ordinal-ordered ``PersonalMatch`` wire names (index = Cap'n Proto ordinal).
"""

RATING_SCALE_KINDS: tuple[str, ...] = ("wholeStars", "halfStars", "points", "thumbs")
"""What kind of scale a store rates titles on.

Ordinal-ordered ``RatingScaleKind`` wire names (index = Cap'n Proto ordinal).
"""

READING_STATUSS: tuple[str, ...] = ("unknown", "none", "wantToRead", "reading", "read", "didNotFinish")
"""Where the account holder is with a title on a store that tracks reading.

Ordinal-ordered ``ReadingStatus`` wire names (index = Cap'n Proto ordinal).
"""

PORTAL_AUTH_MODES: tuple[str, ...] = ("unspecified", "password", "oauth", "none")
"""Portal Accounts connect mode for storefronts.

Ordinal-ordered ``PortalAuthMode`` wire names (index = Cap'n Proto ordinal).
"""

CLI_ARG_KINDS: tuple[str, ...] = ("string", "bool", "int", "path")
"""Value kind for a `CliArgSpec`.

Ordinal-ordered ``CliArgKind`` wire names (index = Cap'n Proto ordinal).
"""

SIGN_IN_FIELD_KINDS: tuple[str, ...] = ("username", "password", "choice", "hidden")
"""What a `SignInField` holds.

Ordinal-ordered ``SignInFieldKind`` wire names (index = Cap'n Proto ordinal).
"""

WORK_KINDS: tuple[str, ...] = ("unspecified", "book", "podcast")
"""What family of creative work a record describes (FRBR work). Every record
names one: `unspecified` is refused by the host, so a guest that forgets
the field fails instead of silently describing a book. Whether a podcast
work is a show or an episode is structural, not a kind: an episode names
its show through `parentProductId`, a show names no parent.

Ordinal-ordered ``WorkKind`` wire names (index = Cap'n Proto ordinal).
"""

EXPRESSION_KINDS: tuple[str, ...] = ("unspecified", "text", "narration", "dramatisation", "graphic", "originalAudio")
"""How a work is realised (FRBR expression): the kind of content you get,
independent of the carrier. A translation is not a kind: the expression's
language and its translator credits say it. `unspecified` is refused.

Ordinal-ordered ``ExpressionKind`` wire names (index = Cap'n Proto ordinal).
"""

MEDIA_KINDS: tuple[str, ...] = ("unspecified", "audio", "ebook", "print")
"""Carrier of an edition (FRBR manifestation): what form you receive.
Whether the host acquires an edition depends on the storefront's
`MediaSupport.fetches` and what the host supports, not on this value
alone. `unspecified` is refused.

Ordinal-ordered ``MediaKind`` wire names (index = Cap'n Proto ordinal).
"""

IDENTIFIER_SCHEMES: tuple[str, ...] = ("isbn", "asin", "openLibraryEdition", "openLibraryWork", "hardcoverBook", "hardcoverEdition", "catalogEdition", "catalogWork", "sourceEdition", "sourceWork")
"""Scheme of an external identifier. The scheme fixes whether the id names a
work or an edition, and whether it is strong (unique) or weak (shared).

Ordinal-ordered ``IdentifierScheme`` wire names (index = Cap'n Proto ordinal).
"""

CREDIT_ROLES: tuple[str, ...] = ("author", "narrator", "translator", "editor", "illustrator", "publisher", "host", "cast", "adaptor")
"""A contributor's responsibility for a work, expression or edition.

Ordinal-ordered ``CreditRole`` wire names (index = Cap'n Proto ordinal).
"""

CREDIT_LEVELS: tuple[str, ...] = ("roleDefault", "work", "expression", "edition")
"""Which level a credit attaches to. Ordinal 0 is the role's usual level, so
a guest sets this only when a credit departs from it.

Ordinal-ordered ``CreditLevel`` wire names (index = Cap'n Proto ordinal).
"""

SCAN_ENTITLEMENTS: tuple[str, ...] = ("unspecified", "purchase", "membership", "loan", "free")
"""On what terms an account holds a scanned title (`ScanBook.entitlement`).

Ordinal-ordered ``ScanEntitlement`` wire names (index = Cap'n Proto ordinal).
"""

HOLDING_ACCESSS: tuple[str, ...] = ("unspecified", "available", "ended")
"""Whether an account can download or play a scanned title now
(`ScanBook.access`).

Ordinal-ordered ``HoldingAccess`` wire names (index = Cap'n Proto ordinal).
"""

FETCHED_FILE_ROLES: tuple[str, ...] = ("unspecified", "part", "whole", "cover", "catalogRecord", "annotations", "archive", "companionPdf")
"""What one fetched file is to the edition it belongs to.

Ordinal-ordered ``FetchedFileRole`` wire names (index = Cap'n Proto ordinal).
"""

CHAPTER_KINDS: tuple[str, ...] = ("unknown", "chapters", "tracks")
"""What a storefront's chapter markers mark (`PlainFetch.chapterKind`).

Ordinal-ordered ``ChapterKind`` wire names (index = Cap'n Proto ordinal).
"""

CATALOG_SORTS: tuple[str, ...] = ("relevance", "popularity", "rating", "title", "author")
"""Catalog search ordering.

Ordinal-ordered ``CatalogSort`` wire names (index = Cap'n Proto ordinal).
"""

CATALOG_FIELDS: tuple[str, ...] = ("any", "author", "narrator", "series", "genre")
"""Catalog search facet restricting which field the query matches.

Ordinal-ordered ``CatalogField`` wire names (index = Cap'n Proto ordinal).
"""

PRICE_LOOKUPS: tuple[str, ...] = ("unspecified", "product", "isbn", "asin", "title")
"""How a purchase-hint query names the title to price.

Ordinal-ordered ``PriceLookup`` wire names (index = Cap'n Proto ordinal).
"""

ABRIDGEMENTS: tuple[str, ...] = ("unknown", "unabridged", "abridged")
"""Whether an edition is abridged.

Ordinal-ordered ``Abridgement`` wire names (index = Cap'n Proto ordinal).
"""

CREDIT_SALES: tuple[str, ...] = ("unknown", "accepted", "refused")
"""Whether a store sells an edition for its membership credits.

Ordinal-ordered ``CreditSale`` wire names (index = Cap'n Proto ordinal).
"""

EXPLICITNESSS: tuple[str, ...] = ("unknown", "clean", "explicit")
"""Whether an edition is marked as explicit (adult) content. A patron scope
can hide explicit editions; `unknown` and `clean` editions stay visible.

Ordinal-ordered ``Explicitness`` wire names (index = Cap'n Proto ordinal).
"""

CUSTOMER_REVIEW_SORTS: tuple[str, ...] = ("mostHelpful", "mostRecent")
"""Order of `ContentSource.listReviews`.

Ordinal-ordered ``CustomerReviewSort`` wire names (index = Cap'n Proto ordinal).
"""

FEED_KINDS: tuple[str, ...] = ("unspecified", "bestseller", "deals", "editorial", "award")
"""What kind of list a feed is, so the host can word and place its shelf.

Ordinal-ordered ``FeedKind`` wire names (index = Cap'n Proto ordinal).
"""

OFFERED_CODECS: tuple[str, ...] = ("unknown", "aac", "alac", "flac", "mp3", "opus", "vorbis", "eac3", "ac4")
"""Audio codec of a stream a store offers (`QualityOffer.codec`). Spelled as
the host's probed codecs are, so an offer compares with a held file.

Ordinal-ordered ``OfferedCodec`` wire names (index = Cap'n Proto ordinal).
"""

OFFERED_AAC_PROFILES: tuple[str, ...] = ("unknown", "lc", "he", "heV2", "xhe")
"""AAC profile of an offered AAC stream (`QualityOffer.aacProfile`).

Ordinal-ordered ``OfferedAacProfile`` wire names (index = Cap'n Proto ordinal).
"""

INVOCATION_PURPOSES: tuple[str, ...] = ("serve", "provision")
"""Why the host opens a plugin's entrypoints (`Invocation.purpose`).

Ordinal-ordered ``InvocationPurpose`` wire names (index = Cap'n Proto ordinal).
"""

PASSAGE_KINDS: tuple[str, ...] = ("unspecified", "plot")
"""What a passage tells about its work.

Ordinal-ordered ``PassageKind`` wire names (index = Cap'n Proto ordinal).
"""

REMOTE_MEDIAS: tuple[str, ...] = ("image", "audio")
"""The kind of public media `MediaDownloader.downloadMedia` downloads.

Ordinal-ordered ``RemoteMedia`` wire names (index = Cap'n Proto ordinal).
"""

METADATA_FIELDS: tuple[str, ...] = ("title", "subtitle", "description", "publisher", "publishedAt", "language", "genres", "tags", "abridgement", "expressionKind", "identifiers", "credits", "series", "chapters", "duration", "explicitness")
"""A field of a `MetadataFileRecord`. Dialects declare in the manifest which
fields their format carries; a parsed record lists the ones its file
states, and a render request lists the ones to write.

Ordinal-ordered ``MetadataField`` wire names (index = Cap'n Proto ordinal).
"""

NOTIFICATION_SEVERITYS: tuple[str, ...] = ("info", "warning", "critical")
"""How urgent a notification is. Routing rules carry a minimum severity.

Ordinal-ordered ``NotificationSeverity`` wire names (index = Cap'n Proto ordinal).
"""

NOTIFICATION_AUDIENCES: tuple[str, ...] = ("operational", "patron", "account")
"""Who a notification type is for. The account audience is reserved to the
host; a plugin may declare only operational and patron types.

Ordinal-ordered ``NotificationAudience`` wire names (index = Cap'n Proto ordinal).
"""

NOTIFICATION_ALERT_ACTIONS: tuple[str, ...] = ("none", "trigger", "resolve")
"""Lifecycle step of an alert, for services such as PagerDuty that open and
close incidents.

Ordinal-ordered ``NotificationAlertAction`` wire names (index = Cap'n Proto ordinal).
"""

NOTIFY_DESTINATION_KINDS: tuple[str, ...] = ("channel", "personal")
"""Kind of destination a `Notifier` sends to.

Ordinal-ordered ``NotifyDestinationKind`` wire names (index = Cap'n Proto ordinal).
"""

NOTIFY_SEND_STATES: tuple[str, ...] = ("accepted", "delivered", "ambiguous", "deferred", "rejected")
"""How far a message, or one recipient's copy, got when `send` returned.

Ordinal-ordered ``NotifySendState`` wire names (index = Cap'n Proto ordinal).
"""

NOTIFY_REPORT_KINDS: tuple[str, ...] = ("delivered", "delayed", "bounced", "complaint")
"""What a service reported about a message after it was accepted.

Ordinal-ordered ``NotifyReportKind`` wire names (index = Cap'n Proto ordinal).
"""

NOTIFY_CHECK_OUTCOMES: tuple[str, ...] = ("passed", "warning", "failed", "skipped")
"""How one deliverability check or piece of advice came out.

Ordinal-ordered ``NotifyCheckOutcome`` wire names (index = Cap'n Proto ordinal).
"""

AI_TASKS: tuple[str, ...] = ("textEmbeddings", "speechToText")
"""What a model does. A model has exactly one task, and the task fixes the
shape of `AiRunParams.input` and of the reply.

Ordinal-ordered ``AiTask`` wire names (index = Cap'n Proto ordinal).
"""

AI_TEXT_ROLES: tuple[str, ...] = ("document", "query")
"""What a text is to an embedding model. Some models embed a search query
differently from the documents it is matched against.

Ordinal-ordered ``AiTextRole`` wire names (index = Cap'n Proto ordinal).
"""

ACTIVITY_KINDS: tuple[str, ...] = ("wish", "follow", "progress", "readingStatus", "rating", "review")
"""What an `ACTIVITY` entry or change is about. Each kind belongs to one
consent scope.

Ordinal-ordered ``ActivityKind`` wire names (index = Cap'n Proto ordinal).
"""

ACTIVITY_FOLLOW_KINDS: tuple[str, ...] = ("series", "person")
"""What a follow follows.

Ordinal-ordered ``ActivityFollowKind`` wire names (index = Cap'n Proto ordinal).
"""

ACTIVITY_OUTCOMES: tuple[str, ...] = ("saved", "unchanged", "outdated")
"""What came of a change.

Ordinal-ordered ``ActivityOutcome`` wire names (index = Cap'n Proto ordinal).
"""

LINK_CODE_KINDS: tuple[str, ...] = ("patron", "library")
"""Whom a link code is for.

Ordinal-ordered ``LinkCodeKind`` wire names (index = Cap'n Proto ordinal).
"""

PROVISION_GRANT_KINDS: tuple[str, ...] = ("none", "apiToken", "oauthAccessToken")
"""What kind of grant the operator gave a guided setup (`ProvisionGrant`).

Ordinal-ordered ``ProvisionGrantKind`` wire names (index = Cap'n Proto ordinal).
"""

OBSERVABILITY_SIGNALS: tuple[str, ...] = ("logs", "traces", "metrics", "dataPoints", "tail")
"""One of the three observability signals, as Cloudflare Workers
Observability separates them.

Ordinal-ordered ``ObservabilitySignal`` wire names (index = Cap'n Proto ordinal).
"""

OBSERVABILITY_ENCODINGS: tuple[str, ...] = ("otlpJson", "otlpProtobuf", "records")
"""How `ObservabilityBatch.body` is encoded.

Ordinal-ordered ``ObservabilityEncoding`` wire names (index = Cap'n Proto ordinal).
"""

METRICS_TEMPORALITYS: tuple[str, ...] = ("cumulative", "delta")
"""Aggregation temporality of the sums and histograms in a metrics batch.

Ordinal-ordered ``MetricsTemporality`` wire names (index = Cap'n Proto ordinal).
"""

FINISHED_STATES: tuple[str, ...] = ("unknown", "unfinished", "finished")
"""Whether the account holder marked a title finished on the store.

Ordinal-ordered ``FinishedState`` wire names (index = Cap'n Proto ordinal).
"""

PERSONAL_WRITE_STATUSS: tuple[str, ...] = ("unknown", "applied", "refused", "failed")
"""What happened to one change of `ContentSource.writePersonalState`.

Ordinal-ordered ``PersonalWriteStatus`` wire names (index = Cap'n Proto ordinal).
"""

LIBRARY_NAME_KINDS: tuple[str, ...] = ("series", "author", "narrator")
"""What a name of the library's books is the name of.

Ordinal-ordered ``LibraryNameKind`` wire names (index = Cap'n Proto ordinal).
"""

DOWNLOAD_STATES: tuple[str, ...] = ("queued", "downloading", "acquired", "failed")
"""How far the download of an edition is. A download just asked for shows once
its account's pace lets it start; until then the edition keeps the state of
the attempt before, or has none.

Ordinal-ordered ``DownloadState`` wire names (index = Cap'n Proto ordinal).
"""

DOWNLOAD_FILTERS: tuple[str, ...] = ("all", "queued", "downloading", "acquired", "failed")
"""Which downloads `Library.downloads` answers.

Ordinal-ordered ``DownloadFilter`` wire names (index = Cap'n Proto ordinal).
"""

DOWNLOAD_ASK_OUTCOMES: tuple[str, ...] = ("queued", "unchanged")
"""What came of asking for a download.

Ordinal-ordered ``DownloadAskOutcome`` wire names (index = Cap'n Proto ordinal).
"""

DB_TYPES: tuple[str, ...] = ("unspecified", "bool", "int64", "float64", "text", "bytes")
"""Universal database cell/parameter domain. Engine-native arrays, enums,
unsigned integers, and JSON text sentinels are not baseline ABI values.

Ordinal-ordered ``DbType`` wire names (index = Cap'n Proto ordinal).
"""

DB_STATEMENT_KINDS: tuple[str, ...] = ("execute", "select", "returning")
"""How the host classifies a statement for result handling.

Ordinal-ordered ``DbStatementKind`` wire names (index = Cap'n Proto ordinal).
"""

DB_RESULT_SELECTIONS: tuple[str, ...] = ("discard", "affectedRows", "rows")
"""Which part of a statement's outcome the caller wants back.

Ordinal-ordered ``DbResultSelection`` wire names (index = Cap'n Proto ordinal).
"""

ISOLATION_REQS: tuple[str, ...] = ("atomicBatch", "nestedSavepoint", "consistentSnapshot")
"""Host → adapter execute. GuestDatabase stays ExecuteRequest-only.

Ordinal-ordered ``IsolationReq`` wire names (index = Cap'n Proto ordinal).
"""

RESOLVED_SQL_TYPES: tuple[str, ...] = ("integer", "real", "text", "blob", "boolean", "null")
"""Resolved BookclerkSQL column type after type checking.

Ordinal-ordered ``ResolvedSqlType`` wire names (index = Cap'n Proto ordinal).
"""

INTEGER_ARITH_KINDS: tuple[str, ...] = ("add", "sub", "mul", "abs")
"""INTEGER `+` `-` `*` `abs` site lowered to overflow -> NULL.

Ordinal-ordered ``IntegerArithKind`` wire names (index = Cap'n Proto ordinal).
"""

__all__ = [
    "PRODUCT_API_VERSION",
    "MAX_SCALAR_BYTES",
    "MAX_STREAM_WINDOW_BYTES",
    "MAX_LIST_PAGE",
    "MAX_BATCH_KEYS",
    "MAX_CHANGES_PAGE",
    "MAX_CHANGES_CURSOR_BYTES",
    "MAX_CHECKPOINT_BYTES",
    "MAX_SCAN_PAGE_BOOKS",
    "MAX_SCAN_CURSOR_BYTES",
    "MAX_PERSONAL_STATE_BATCH",
    "MAX_REVIEW_TITLE_BYTES",
    "MAX_REVIEW_TEXT_BYTES",
    "MAX_CUSTOMER_REVIEWS",
    "MAX_CUSTOMER_REVIEW_TEXT_BYTES",
    "MAX_CUSTOMER_REVIEW_FIELD_BYTES",
    "MAX_PERSONAL_TITLE_IDENTIFIERS",
    "MAX_PERSONAL_STORE_REF_BYTES",
    "MAX_WANTED_TITLES",
    "MAX_WANTED_TITLE_BYTES",
    "MAX_WANTED_TITLE_AUTHORS",
    "MAX_WANTED_TITLE_AUTHOR_BYTES",
    "MAX_REFRESHED_CREDENTIAL_BYTES",
    "MAX_EVENT_CURSOR_BYTES",
    "MAX_IDENTIFIER_BYTES",
    "MAX_EXTERNAL_ID_BYTES",
    "MAX_CRON_BYTES",
    "MAX_CONFIG_PAYLOAD_BYTES",
    "MAX_EVENT_PAYLOAD_BYTES",
    "MAX_KV_VALUE_BYTES",
    "MAX_FETCHED_FILES",
    "MAX_FETCH_KEY_BYTES",
    "MAX_FETCH_VALIDATOR_BYTES",
    "MAX_DOWNLOAD_URLS",
    "MAX_IMAGE_BYTES",
    "MAX_AUDIO_BYTES",
    "MAX_DOWNLOAD_HEADER_BYTES",
    "MAX_METADATA_FILE_BYTES",
    "MAX_METADATA_FILE_DESCRIPTION_BYTES",
    "MAX_METADATA_FILE_TEXT_BYTES",
    "MAX_METADATA_FILE_LIST_ENTRIES",
    "MAX_METADATA_FILE_CHAPTERS",
    "MAX_NOTIFICATION_TITLE_BYTES",
    "MAX_NOTIFICATION_TEXT_BYTES",
    "MAX_NOTIFICATION_HTML_BYTES",
    "MAX_NOTIFICATION_FIELDS",
    "MAX_NOTIFICATION_FIELD_BYTES",
    "MAX_NOTIFIER_ADDRESS_BYTES",
    "MAX_MESSAGE_THEME_LOGO_BYTES",
    "MAX_NOTIFY_RECIPIENTS",
    "MAX_NOTIFY_RECIPIENT_KEY_BYTES",
    "MAX_NOTIFY_CODE_BYTES",
    "MAX_NOTIFY_REPORTS",
    "MAX_DELIVERABILITY_CHECKS",
    "MAX_DELIVERABILITY_ADVICE",
    "DELIVERABILITY_CHECK_DEADLINE_MS",
    "MAX_OBSERVABILITY_BATCH_BYTES",
    "OBSERVABILITY_CALL_DEADLINE_MS",
    "MAX_OBSERVABILITY_MESSAGE_BYTES",
    "MAX_OBSERVABILITY_RETRY_AFTER_MS",
    "MAX_OBSERVABILITY_QUERY_SQL_BYTES",
    "MAX_OBSERVABILITY_QUERY_ROWS",
    "MAX_OBSERVABILITY_QUERY_REPLY_BYTES",
    "MAX_OBSERVABILITY_QUERY_COLUMNS",
    "MAX_OBSERVABILITY_HOT_ROWS_BYTES",
    "MAX_OBSERVABILITY_HOT_SKIP_KEYS",
    "MAX_OBSERVABILITY_QUERY_EXTRA_TABLES",
    "MAX_OBSERVABILITY_QUERY_SKIP_KEYS",
    "MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS",
    "MAX_DATA_POINT_BLOBS",
    "MAX_DATA_POINT_DOUBLES",
    "MAX_DATA_POINT_INDEXES",
    "MAX_DATA_POINT_BLOB_BYTES",
    "MAX_DATA_POINT_INDEX_BYTES",
    "ACTIVITY_CALLS_PER_MINUTE",
    "PATRON_CALLS_PER_MINUTE",
    "MAX_ACTIVITY_PAGE",
    "MAX_ACTIVITY_CURSOR_BYTES",
    "MAX_ACTIVITY_ID_BYTES",
    "MAX_WISH_TEXT_BYTES",
    "MAX_PATRON_EXTERNAL_ID_BYTES",
    "MAX_PATRON_LINK_LABEL_BYTES",
    "LINK_CODE_CHARS",
    "LINK_CODE_LIFETIME_MS",
    "LIBRARY_CALLS_PER_MINUTE",
    "DISCOVER_CALLS_PER_MINUTE",
    "MAX_STORE_BOOK_PAGE",
    "MAX_SEARCH_TEXT_BYTES",
    "MAX_FINGERPRINT_FILES",
    "MAX_FINGERPRINT_READ_BYTES",
    "MAX_DATA_POINTS_PER_INVOCATION",
    "DATA_POINTS_PER_MINUTE",
    "MAX_DATASET_SERIES",
    "OBSERVABILITY_EXTRA_ROWS_REFUSED",
    "OBSERVABILITY_HOT_ROWS_AFTER",
    "OBSERVABILITY_DATA_POINT_EVENT",
    "MAX_GENRE_LABELS",
    "MAX_GENRE_LABEL_PIECES",
    "MAX_GENRE_LABEL_PIECE_BYTES",
    "MAX_AI_MODEL_NAME_BYTES",
    "MAX_AI_MODELS",
    "MAX_AI_EMBED_TEXTS",
    "MAX_AI_EMBED_TEXT_BYTES",
    "MAX_AI_EMBED_DIMENSIONS",
    "MAX_AI_LANGUAGES",
    "AI_SPEECH_SAMPLE_RATE_HZ",
    "MAX_AI_SPEECH_AUDIO_BYTES",
    "MAX_AI_SPEECH_HINTS",
    "MAX_AI_SPEECH_HINT_BYTES",
    "MAX_AI_SPEECH_TEXT_BYTES",
    "MAX_AI_SPEECH_WORDS",
    "MAX_AI_SPEECH_WORD_BYTES",
    "MAX_METADATA_AUDIO_FILES",
    "MAX_KV_KEY_BYTES",
    "MAX_SOCKET_FRAME_BYTES",
    "MAX_SOCKET_ATTACHMENT_BYTES",
    "MAX_SOCKETS_PER_INSTANCE",
    "MAX_ORIGIN_SOCKETS_PER_INSTANCE",
    "MAX_SOCKET_AUTO_RESPONSES",
    "MAX_SOCKET_AUTO_RESPONSE_BYTES",
    "MIN_SOCKET_HEARTBEAT_MS",
    "MAX_SOCKET_HEARTBEAT_MS",
    "MAX_SOCKET_HEARTBEAT_MATCHES",
    "MAX_SOCKET_TRUST_ANCHORS",
    "MAX_SOCKET_TRUST_ANCHOR_BYTES",
    "MAX_SOCKET_SERVER_NAME_BYTES",
    "MAX_SOCKET_URL_BYTES",
    "MAX_SOCKET_HEADERS",
    "MAX_ORIGIN_HEADERS",
    "MAX_ORIGIN_HEADER_BYTES",
    "MAX_ORIGIN_TARGET_BYTES",
    "MAX_INGRESS_ORIGIN_BYTES",
    "MAX_ORIGIN_REFUSAL_BODY_BYTES",
    "MAX_WEBHOOK_PULL_BATCH",
    "MAX_WEBHOOK_LEASE_ID_BYTES",
    "MAX_WEBHOOK_VISIBILITY_MS",
    "MAX_WEBHOOK_BODY_BYTES",
    "MAX_SIGN_IN_PATH_BYTES",
    "MAX_SIGN_IN_TARGET_BYTES",
    "MAX_SIGN_IN_HEADERS",
    "MAX_SIGN_IN_HEADER_BYTES",
    "MAX_SIGN_IN_REQUEST_BODY_BYTES",
    "MAX_SIGN_IN_RESPONSE_BODY_BYTES",
    "MAX_SIGN_IN_FORM_FIELDS",
    "MAX_SIGN_IN_FIELD_OPTIONS",
    "MAX_SIGN_IN_FORM_TEXT_BYTES",
    "MAX_WEBHOOK_HEADERS",
    "MAX_WEBHOOK_NAME_BYTES",
    "MAX_WEBHOOK_HEADER_VALUE_BYTES",
    "MAX_WEBHOOK_RESPONSE_BYTES",
    "MAX_WEBHOOK_RESPONSE_MS",
    "MAX_PROVISION_TOKEN_BYTES",
    "MAX_PROVISION_SECRET_BYTES",
    "MAX_PROVISION_SECRETS",
    "MAX_PROVISION_SETTINGS_BYTES",
    "MAX_PROVISION_SUMMARY_LINES",
    "MAX_PROVISION_SUMMARY_LINE_BYTES",
    "MAX_KV_METADATA_BYTES",
    "MAX_NETWORK_GRANT_ENTRIES",
    "MAX_HOST_ENV_VALUE_BYTES",
    "MAX_HOST_FILE_BYTES",
    "MAX_HOST_FILES_TOTAL_BYTES",
    "MAX_HOST_FILE_ENTRIES",
    "MAX_SUBSCRIPTION_CHANNEL_BYTES",
    "MAX_SUBSCRIPTION_CHANNELS",
    "MAX_COMMIT_NOTICES_PER_REQUEST",
    "MAX_TXN_LOCKS_PER_REQUEST",
    "MAX_TXN_LOCK_NAME_BYTES",
    "MAX_NOTIFICATION_WAIT_MS",
    "MAX_METADATA_EDITION_IDS",
    "MAX_METADATA_GROUP_EDITIONS",
    "MAX_METADATA_GROUP_IDENTIFIERS",
    "MAX_PASSAGE_IDS",
    "MAX_PASSAGE_LANGUAGES",
    "MAX_PASSAGES",
    "MAX_PASSAGE_BYTES",
    "MAX_PASSAGE_FIELD_BYTES",
    "MAX_PERSON_IDS",
    "MAX_PERSON_WORK_IDS",
    "MAX_PERSON_LANGUAGES",
    "MAX_PERSON_ENTRIES",
    "MAX_BIOGRAPHY_BYTES",
    "MAX_PERSON_FIELD_BYTES",
    "MAX_PERSON_LABEL_BYTES",
    "MAX_PLUGIN_MIGRATION_OPS",
    "MAX_PLUGIN_MIGRATION_TOTAL_OPS",
    "MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES",
    "FEATURE_SCALAR_LIMITS",
    "FEATURE_STREAMS",
    "FEATURE_STORAGE_COPY",
    "FEATURE_STORAGE_MOVE",
    "FEATURE_STORAGE_MOVE_MANY",
    "FEATURE_STORAGE_DELETE_IF_MATCH",
    "FEATURE_STORAGE_DELETE_MANY",
    "FEATURE_STORAGE_HEAD_MANY",
    "FEATURE_STORAGE_CONDITIONAL_WRITE",
    "FEATURE_STORAGE_CHECKED_WRITE",
    "FEATURE_STORAGE_CHANGES",
    "FEATURE_STORAGE_TRANSLATE_KEYS",
    "FEATURE_STORAGE_CONDITIONED_MOVE",
    "OBJECT_CHANGE_KINDS",
    "SETTING_NETWORK_KINDS",
    "SETTING_GRANT_STATES",
    "PLUGIN_ERROR_CODES",
    "ENTRYPOINTS",
    "PERSONAL_MATCHS",
    "RATING_SCALE_KINDS",
    "READING_STATUSS",
    "PORTAL_AUTH_MODES",
    "CLI_ARG_KINDS",
    "SIGN_IN_FIELD_KINDS",
    "WORK_KINDS",
    "EXPRESSION_KINDS",
    "MEDIA_KINDS",
    "IDENTIFIER_SCHEMES",
    "CREDIT_ROLES",
    "CREDIT_LEVELS",
    "SCAN_ENTITLEMENTS",
    "HOLDING_ACCESSS",
    "FETCHED_FILE_ROLES",
    "CHAPTER_KINDS",
    "CATALOG_SORTS",
    "CATALOG_FIELDS",
    "PRICE_LOOKUPS",
    "ABRIDGEMENTS",
    "CREDIT_SALES",
    "EXPLICITNESSS",
    "CUSTOMER_REVIEW_SORTS",
    "FEED_KINDS",
    "OFFERED_CODECS",
    "OFFERED_AAC_PROFILES",
    "INVOCATION_PURPOSES",
    "PASSAGE_KINDS",
    "REMOTE_MEDIAS",
    "METADATA_FIELDS",
    "NOTIFICATION_SEVERITYS",
    "NOTIFICATION_AUDIENCES",
    "NOTIFICATION_ALERT_ACTIONS",
    "NOTIFY_DESTINATION_KINDS",
    "NOTIFY_SEND_STATES",
    "NOTIFY_REPORT_KINDS",
    "NOTIFY_CHECK_OUTCOMES",
    "AI_TASKS",
    "AI_TEXT_ROLES",
    "ACTIVITY_KINDS",
    "ACTIVITY_FOLLOW_KINDS",
    "ACTIVITY_OUTCOMES",
    "LINK_CODE_KINDS",
    "PROVISION_GRANT_KINDS",
    "OBSERVABILITY_SIGNALS",
    "OBSERVABILITY_ENCODINGS",
    "METRICS_TEMPORALITYS",
    "FINISHED_STATES",
    "PERSONAL_WRITE_STATUSS",
    "LIBRARY_NAME_KINDS",
    "DOWNLOAD_STATES",
    "DOWNLOAD_FILTERS",
    "DOWNLOAD_ASK_OUTCOMES",
    "DB_TYPES",
    "DB_STATEMENT_KINDS",
    "DB_RESULT_SELECTIONS",
    "ISOLATION_REQS",
    "RESOLVED_SQL_TYPES",
    "INTEGER_ARITH_KINDS",
]
