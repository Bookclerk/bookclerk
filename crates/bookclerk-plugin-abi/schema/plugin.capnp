# Bookclerk plugin ABI — object-capability Workers RPC (`api_version = 3`).
#
# This file is the first supported plugin contract. Discarded development
# compatibility fields were removed and ordinals compacted. From this contract
# forward:
# - `apiVersion` / `plugin.toml` `api_version` is the single incompatible ABI
#   version. Manifest `api_version` and `describe().apiVersion` must match.
# - Named `rpcFeatures` negotiate optional facilities. Required features are
#   rejected at spawn when missing.
# - Do not reuse field, method, or union ordinals after the v1 schema freeze.
#   Before the freeze, renumbering is allowed when every first-party plugin and
#   SDK is updated in the same change (see docs/adr/library-data-model.md).
# - Unknown enum/union members: preserve the wire code and fail closed or
#   return typed `unsupported`. Never collapse unknown codes to `internal`.
# - Every variable-length field is bounded by the constants below.
# - Identifiers are non-empty `[a-z][a-z0-9_]{0,63}`. Timestamps are UTC
#   unix milliseconds (UInt64); zero means omitted.
# - Absent entrypoints are null capabilities in `Entrypoints`; absent methods
#   return typed `unsupported`.
# - `describe()` advertises typed `PluginCapabilities` (exported entrypoints,
#   triggers, bindings). The signed manifest plus the operator grant is the
#   host allowlist; a guest that widens beyond either is refused.
# - The guest root is `PluginWorker`: `describe()`, then
#   `open(invocation, bindings)` returns the exported `Entrypoints` for one
#   invocation. Bindings (`env` in the Workers idiom) carry config, secrets,
#   the `EVENTS` publisher, named `[[queues.producers]]` producers, and named
#   `[[databases]]` sessions.
#
# Authors never see transport-private capability table indexes. Public types
# are the interfaces below plus TypeScript `BookclerkEntrypoint`. ByteSource is
# the Cap'n Proto realization of a transferred byte ReadableStream.
#
# Method results are typed success/error unions. SDKs map `err` onto a thrown
# PluginError. Unknown future `code` strings MUST be preserved.
@0x816df58cae22db0c;

# Product ABI version (`plugin.toml` `api_version` / `describe().apiVersion`).
const apiVersion :UInt32 = 3;
# Maximum decoded size of an ordinary RPC scalar value (not a stream window).
const maxScalarBytes :UInt32 = 262144;
# Maximum bytes returned by one `ByteSource.pull` (flow-control window).
const maxStreamWindowBytes :UInt32 = 1048576;
# Maximum objects in one `Destination.list` page.
const maxListPage :UInt32 = 256;
# Maximum keys or key pairs in one `Destination.moveMany`, `deleteMany` or
# `headMany` call, and maximum outcomes in one reply.
const maxBatchKeys :UInt32 = 256;
# Maximum changes in one `Destination.changes` page.
const maxChangesPage :UInt32 = 256;
# Maximum bytes of a `Destination.changes` cursor.
const maxChangesCursorBytes :UInt32 = 4096;
# Maximum job / event checkpoint payload size (bytes).
const maxCheckpointBytes :UInt32 = 65536;
# Maximum titles, and separately removed product ids, in one `ScanPage`.
const maxScanPageBooks :UInt32 = 500;
# Maximum bytes of a scan cursor or sync token.
const maxScanCursorBytes :UInt32 = 4096;
# Maximum store product ids in one `ContentSource.readPersonalState` call,
# changes in one `writePersonalState` call, and entries or outcomes in one
# reply to either.
const maxPersonalStateBatch :UInt32 = 50;
# Maximum bytes of a patron's review title (`PersonalStateEntry.reviewTitle`).
const maxReviewTitleBytes :UInt32 = 256;
# Maximum bytes of a patron's review text (`PersonalStateEntry.reviewText`).
const maxReviewTextBytes :UInt32 = 8192;
# Maximum identifiers on one `PersonalTitleRef`.
const maxPersonalTitleIdentifiers :UInt32 = 16;
# Maximum bytes of a store's own reference for a title
# (`PersonalStateEntry.storeRef`, `PersonalTitleRef.storeRef`).
const maxPersonalStoreRefBytes :UInt32 = 256;
# Maximum titles on one page of `ContentSource.listWantedTitles`.
const maxWantedTitles :UInt32 = 50;
# Maximum bytes of a wanted title's name, and of its cover URL.
const maxWantedTitleBytes :UInt32 = 2048;
# Maximum authors on one `WantedTitle`.
const maxWantedTitleAuthors :UInt32 = 16;
# Maximum bytes of one author's name on a `WantedTitle`.
const maxWantedTitleAuthorBytes :UInt32 = 256;
# Maximum episodes on one page of `ContentSource.listEpisodes`.
const maxEpisodePage :UInt32 = 200;
# Maximum bytes of a show's address (`ListEpisodesParams.address`,
# `EpisodePage.movedTo`, `FetchTitleParams.showAddress`) and of a page link.
const maxShowAddressBytes :UInt32 = 2048;
# Maximum bytes of refreshed credentials a storefront hands back
# (`ScanPage.refreshedCredentials`, `PlainFetch.refreshedCredentials`,
# `QualityOffersResult.refreshedCredentials`,
# `RefreshCredentialsResult.refreshedCredentials`).
const maxRefreshedCredentialBytes :UInt32 = 65536;
# Maximum bytes of an `EventReadRequest.after` / `EventReadPage.cursor`.
const maxEventCursorBytes :UInt32 = 512;
# Maximum plugin / account identifier length (bytes).
const maxIdentifierBytes :UInt32 = 64;
# Maximum length (bytes) of an `Identifier.value` in the replies the host
# checks (`MetadataEditions`, `WantedTitles`): a source id's 64-byte label,
# a colon and 128 bytes of value.
const maxExternalIdBytes :UInt32 = 193;
# Maximum `[triggers] crons` source length (bytes), as in `ScheduledController.cron`.
const maxCronBytes :UInt32 = 128;
# Maximum granted config payload size (bytes).
const maxConfigPayloadBytes :UInt32 = 65536;
# Maximum decoded size of a domain-event scalar payload (not a stream).
const maxEventPayloadBytes :UInt32 = 65536;
# Largest `KvNamespace` value in bytes; a `[[kv_namespaces]]` row may lower
# its own cap but never raise it past this.
const maxKvValueBytes :UInt32 = 1048576;
# Most files in one `PlainFetch.files` list; the host refuses more.
const maxFetchedFiles :UInt32 = 512;
# Longest `FetchedStream.key` / `FetchResume.key`, in bytes.
const maxFetchKeyBytes :UInt32 = 64;
# Longest `FetchedStream.validator` / `FetchResume.validator`, in bytes.
const maxFetchValidatorBytes :UInt32 = 256;
# Most URLs in one `MediaDownloader.downloadMedia` call.
const maxDownloadUrls :UInt32 = 32;
# Largest image body `MediaDownloader.downloadMedia` may return for one URL
# (`media = image`).
const maxImageBytes :UInt32 = 10485760;
# Largest audio body `MediaDownloader.downloadMedia` may return for one URL
# (`media = audio`): a storefront's sample of up to ten minutes at a store's
# own bitrate.
const maxAudioBytes :UInt32 = 33554432;
# Longest cache header value, in bytes, `MediaDownloader.downloadMedia` carries in
# either direction (a condition the host sends, a header the server sent).
# The host ignores a longer header the fetcher returns.
const maxDownloadHeaderBytes :UInt32 = 1024;
# Largest metadata file `MetadataFiles.parse` reads and `MetadataFiles.render`
# returns. The host skips a larger sidecar before any plugin sees it.
const maxMetadataFileBytes :UInt32 = 262144;
# Longest description a `MetadataFileRecord` carries, in UTF-8 bytes.
const maxMetadataFileDescriptionBytes :UInt32 = 65536;
# Longest other text value in a `MetadataFileRecord` (a title, a name, a
# genre, a chapter title), in UTF-8 bytes.
const maxMetadataFileTextBytes :UInt32 = 1024;
# Most entries in each list of a `MetadataFileRecord` other than chapters
# (credits, genres, tags, identifiers, series).
const maxMetadataFileListEntries :UInt32 = 256;
# Most chapters in a `MetadataFileRecord`.
const maxMetadataFileChapters :UInt32 = 2000;
# Longest `NotificationMessage.title` and `NotificationField` name, in UTF-8
# bytes.
const maxNotificationTitleBytes :UInt32 = 256;
# Longest `NotificationMessage.text` or `markdown`, in UTF-8 bytes.
const maxNotificationTextBytes :UInt32 = 16384;
# Longest `NotificationMessage.html`, in UTF-8 bytes.
const maxNotificationHtmlBytes :UInt32 = 65536;
# Most `NotificationField`s on one message or raise.
const maxNotificationFields :UInt32 = 25;
# Longest `NotificationField.value`, link, group key or alert key, in UTF-8
# bytes.
const maxNotificationFieldBytes :UInt32 = 1024;
# Longest destination address document (`addressJson`), in UTF-8 bytes.
const maxNotifierAddressBytes :UInt32 = 4096;
# Largest `MessageThemeLogo.png`, in bytes.
const maxMessageThemeLogoBytes :UInt32 = 32768;
# Most `NotifyRecipientResult`s one `Notifier.send` answers, and most
# recipient keys `NotifySendParams.recipients` names.
const maxNotifyRecipients :UInt32 = 50;
# Longest recipient key, in bytes.
const maxNotifyRecipientKeyBytes :UInt32 = 64;
# Longest diagnostic code (`550 5.1.1`), in bytes.
const maxNotifyCodeBytes :UInt32 = 32;
# Most `NotifyDeliveryReport`s one `NotificationRaiser.report` takes.
const maxNotifyReports :UInt32 = 100;
# Most `NotifyDeliverabilityCheck`s one deliverability report lists.
const maxDeliverabilityChecks :UInt32 = 8;
# Most `NotifyDeliverabilityAdvice` entries one deliverability report lists.
const maxDeliverabilityAdvice :UInt32 = 32;
# Longest `Notifier.checkDeliverability` may run, in milliseconds: checkers
# that read a delivered message need time for it to arrive.
const deliverabilityCheckDeadlineMs :UInt32 = 120000;
# Largest `ObservabilityBatch.body` the host sends, in bytes (480 KiB); a
# destination may declare a smaller `[observability] max_batch_bytes`. The
# call that carries it, envelope included, stays under the 512 KiB a call to
# a workerd guest may hold.
const maxObservabilityBatchBytes :UInt32 = 491520;
# Longest one `ObservabilityDestination` handler call may run, in
# milliseconds; a call past it is cancelled and its batch retried.
const observabilityCallDeadlineMs :UInt32 = 30000;
# Longest message in an `ObservabilityOutcome`, in UTF-8 bytes; the host
# keeps the first this many.
const maxObservabilityMessageBytes :UInt32 = 1024;
# Longest wait an `ObservabilityOutcome.retry` may ask for, in milliseconds;
# a longer `retryAfterMs` is cut to it.
const maxObservabilityRetryAfterMs :UInt32 = 300000;
# Largest `ObservabilityQuery.sql`, in UTF-8 bytes.
const maxObservabilityQuerySqlBytes :UInt32 = 16384;
# Most rows one `ObservabilityDestination.query` answer carries.
const maxObservabilityQueryRows :UInt32 = 10000;
# Largest `ObservabilityRows.rows`, in bytes (480 KiB), so the answer
# fits the 512 KiB a call to a workerd guest may hold; a store cuts the
# rows to fit and sets `truncated`.
const maxObservabilityQueryReplyBytes :UInt32 = 491520;
# Most columns one `ObservabilityDestination.query` answer carries.
const maxObservabilityQueryColumns :UInt32 = 256;
# Largest `ObservabilityHotRows` answer: its tables' Parquet bytes and its
# `skipKeys` together (40 KiB), so one answer fits a 64 KiB node queue
# message once base64-encoded. A store whose recent rows are larger pages
# them out instead and answers `pagedOut`.
const maxObservabilityHotRowsBytes :UInt32 = 40960;
# Most keys in one `ObservabilityHotRows.skipKeys`; a store with more files
# in flight pages out instead.
const maxObservabilityHotSkipKeys :UInt32 = 16;
# Most `ObservabilityQuery.extraRows` entries (32 stores, three tables
# each).
const maxObservabilityQueryExtraTables :UInt32 = 96;
# Most `ObservabilityQuery.skipKeys` (32 stores' `skipKeys`).
const maxObservabilityQuerySkipKeys :UInt32 = 512;
# Most `ObservabilityQuery.pagedOutKeys` (32 stores' `pagedOutFiles`), and
# so most `ObservabilityRows.omittedKeys`.
const maxObservabilityQueryPagedOutKeys :UInt32 = 512;
# Most blobs one `DataPoint` carries (Workers Analytics Engine's limit).
const maxDataPointBlobs :UInt32 = 20;
# Most doubles one `DataPoint` carries (Workers Analytics Engine's limit).
const maxDataPointDoubles :UInt32 = 20;
# Most indexes one `DataPoint` carries (Workers Analytics Engine's limit).
const maxDataPointIndexes :UInt32 = 1;
# Largest total size of one `DataPoint`'s blobs, in bytes (16 KiB).
const maxDataPointBlobBytes :UInt32 = 16384;
# Largest `DataPoint` index, in bytes.
const maxDataPointIndexBytes :UInt32 = 96;
# Most `Activity` calls (lookups and changes together) one plugin session may
# make in a minute; later calls answer `rate_limited`.
const activityCallsPerMinute :UInt32 = 120;
# Most `Patrons` calls one plugin session may make in a minute; later calls
# answer `rate_limited`.
const patronCallsPerMinute :UInt32 = 60;
# Most entries in one `ActivityPage` or `PatronPage`; also what a `limit` of 0
# asks for.
const maxActivityPage :UInt32 = 200;
# Longest cursor of an `ActivityPage` or `PatronPage`, in UTF-8 bytes.
const maxActivityCursorBytes :UInt32 = 512;
# Longest book, series or person identifier in an `Activity` call, in UTF-8
# bytes.
const maxActivityIdBytes :UInt32 = 256;
# Longest `WishAdd.title` or `WishAdd.authors`, in UTF-8 bytes.
const maxWishTextBytes :UInt32 = 1024;
# Longest `PatronLinkParams.externalId`, in UTF-8 bytes.
const maxPatronExternalIdBytes :UInt32 = 256;
# Longest `PatronLinkParams.label`, in UTF-8 bytes.
const maxPatronLinkLabelBytes :UInt32 = 128;
# Characters of a link code (`[link_codes]`), in Crockford's base 32 and
# without the hyphen the web app shows in the middle.
const linkCodeChars :UInt32 = 8;
# How long a link code works, in milliseconds (ten minutes).
const linkCodeLifetimeMs :UInt32 = 600000;
# Most `Library` calls one plugin session may make in a minute; later calls
# answer `rate_limited`.
const libraryCallsPerMinute :UInt32 = 120;
# Most `Discover` calls one plugin session may make in a minute; later calls
# answer `rate_limited`. Lower than the others because a search asks the
# stores.
const discoverCallsPerMinute :UInt32 = 20;
# Most books in one `StoreBookPage`; also what a `limit` of 0 asks for.
const maxStoreBookPage :UInt32 = 48;
# Longest `BookSearch.query` or `StoreSearch.query`, in UTF-8 bytes.
const maxSearchTextBytes :UInt32 = 256;
# Most audio files in one `FingerprintedCopy`. A copy in more files is left
# out of the listing.
const maxFingerprintFiles :UInt32 = 2000;
# Most bytes one `Library.fingerprint` call answers.
const maxFingerprintReadBytes :UInt32 = 131072;
# Most data points one invocation may write across all its
# `MetricsDataset` bindings; later writes answer `limit_exceeded`.
const maxDataPointsPerInvocation :UInt32 = 250;
# Most data points a plugin instance keeps in a minute before the host
# samples them (equitably per index, each kept point weighted by its
# sample interval, as Workers Analytics Engine does).
const dataPointsPerMinute :UInt32 = 1000;
# Most distinct blob combinations one dataset keeps per metrics interval;
# further combinations fold into one series marked
# `otel.metric.overflow = true`.
const maxDatasetSeries :UInt32 = 1000;
# How a store's `invalid_params` message starts when it cannot read the
# `ObservabilityQuery.extraRows` another replica handed over; the host
# then asks again without them and names those replicas partial.
const observabilityExtraRowsRefused :Text = "extraRows";
# The `ObservabilityHotRows.skipKeys` prefix that names files a replica
# writes after it answered: `after:<writer as 16 hex digits>-<sequence>`
# skips that writer's files with this sequence or a later one. In
# `ObservabilityPagedOutFiles.keys` it names the same files as the ones the
# replica wrote its rows to.
const observabilityHotRowsAfter :Text = "after:";
# The event name of every log record in a `dataPoints` batch: one record
# is one custom data point, its time the point's, its attributes
# `bookclerk.plugin`, `bookclerk.dataset`, `index1`, `blob1` onwards,
# `double1` onwards and `_sample_interval`.
const observabilityDataPointEvent :Text = "bookclerk.data_point";
# Most `GenreLabel` paths one title record carries; the host keeps the first
# this many.
const maxGenreLabels :UInt32 = 64;
# Most pieces one `GenreLabel` path holds; the host keeps the broadest this
# many.
const maxGenreLabelPieces :UInt32 = 8;
# Longest `GenreLabelPiece.name` or `sourceId`, in UTF-8 bytes; the host
# drops a longer piece.
const maxGenreLabelPieceBytes :UInt32 = 256;
# Longest `AiModel.name`, in UTF-8 bytes (`@<plugin id>/<model id>`).
const maxAiModelNameBytes :UInt32 = 192;
# Most models one `AiModels.models` reply lists.
const maxAiModels :UInt32 = 64;
# Most texts in one `AiTextEmbeddingsInput`.
const maxAiEmbedTexts :UInt32 = 64;
# Longest text in an `AiTextEmbeddingsInput`, in UTF-8 bytes.
const maxAiEmbedTextBytes :UInt32 = 16384;
# Most numbers in one embedding vector.
const maxAiEmbedDimensions :UInt32 = 4096;
# Most language tags on one `AiModel`.
const maxAiLanguages :UInt32 = 64;
# Samples per second of the audio in an `AiSpeechToTextInput`.
const aiSpeechSampleRateHz :UInt32 = 16000;
# Longest audio in one `AiSpeechToTextInput`, in bytes: 60 seconds of
# 16-bit samples at `aiSpeechSampleRateHz`.
const maxAiSpeechAudioBytes :UInt32 = 1920000;
# Most hints in one `AiSpeechToTextInput`.
const maxAiSpeechHints :UInt32 = 64;
# Longest hint in an `AiSpeechToTextInput`, in UTF-8 bytes.
const maxAiSpeechHintBytes :UInt32 = 128;
# Longest `AiSpeechToTextOutput.text`, in UTF-8 bytes.
const maxAiSpeechTextBytes :UInt32 = 16384;
# Most words in one `AiSpeechToTextOutput`.
const maxAiSpeechWords :UInt32 = 1024;
# Longest `AiSpeechWord.text`, in UTF-8 bytes.
const maxAiSpeechWordBytes :UInt32 = 128;
# Most entries in `MetadataFileRenderParams.audioFiles`.
const maxMetadataAudioFiles :UInt32 = 4096;
# Longest `KvNamespace` key in UTF-8 bytes.
const maxKvKeyBytes :UInt32 = 512;
# Largest WebSocket message, text or binary, that `Sockets.send` accepts or
# `SocketHandler.message` delivers.
const maxSocketFrameBytes :UInt32 = 262144;
# Largest per-socket attachment the host keeps for a sleeping guest.
const maxSocketAttachmentBytes :UInt32 = 2048;
# Most host-brokered sockets one plugin instance may hold open at once.
const maxSocketsPerInstance :UInt32 = 8;
# Most sockets into the library (accepted `Origin.connect` upgrades) one
# relay ingress instance may hold at once, apart from `maxSocketsPerInstance`:
# the host holds them in process, not in the socket broker.
const maxOriginSocketsPerInstance :UInt32 = 256;
# Most heartbeat pairs one `Sockets.connect` may declare.
const maxSocketAutoResponses :UInt32 = 4;
# Largest heartbeat request or response frame, in bytes.
const maxSocketAutoResponseBytes :UInt32 = 256;
# Shortest `SocketHeartbeat.intervalMs`, in milliseconds (one second).
const minSocketHeartbeatMs :UInt32 = 1000;
# Longest `SocketHeartbeat.intervalMs`, in milliseconds (one hour).
const maxSocketHeartbeatMs :UInt32 = 3600000;
# Most matchers in `SocketHeartbeat.acks`, and separately in its `requests`.
const maxSocketHeartbeatMatches :UInt32 = 4;
# Most trust anchors one `tls://` `Sockets.connect` may supply.
const maxSocketTrustAnchors :UInt32 = 4;
# Largest DER certificate in `SocketConnectRequest.trustAnchors`, in bytes.
const maxSocketTrustAnchorBytes :UInt32 = 8192;
# Longest `SocketConnectRequest.serverName`, in bytes (a DNS name's limit).
const maxSocketServerNameBytes :UInt32 = 253;
# Longest `SocketConnectRequest.url`, in bytes.
const maxSocketUrlBytes :UInt32 = 2048;
# Most request headers, and separately subprotocols, on one `Sockets.connect`.
const maxSocketHeaders :UInt32 = 16;
# Most header fields on one `Origin.fetch` request, and separately on its
# response.
const maxOriginHeaders :UInt32 = 128;
# Largest total UTF-8 bytes of header names and values on one `Origin.fetch`
# request, and separately on its response.
const maxOriginHeaderBytes :UInt32 = 65536;
# Longest `OriginRequest.target` (path and query), in bytes.
const maxOriginTargetBytes :UInt32 = 8192;
# Longest `IngressStarted.origin`, in bytes.
const maxIngressOriginBytes :UInt32 = 253;
# Largest body of an `OriginRefusal` (the library's answer to a WebSocket
# upgrade it did not accept), in bytes; a longer body is cut to this.
const maxOriginRefusalBodyBytes :UInt32 = 65536;
# Most deliveries one `Webhooks.pull` returns.
const maxWebhookPullBatch :UInt32 = 100;
# Longest `WebhookDelivery.leaseId`, in bytes.
const maxWebhookLeaseIdBytes :UInt32 = 128;
# Longest `Webhooks.pull` visibility timeout, in milliseconds (12 hours).
const maxWebhookVisibilityMs :UInt32 = 43200000;
# Largest stored webhook request body, in bytes (1 MiB); a `[[webhooks]]`
# row may lower its own cap but never raise it past this.
const maxWebhookBodyBytes :UInt32 = 1048576;
# Longest `SignInOffer.path`, in bytes.
const maxSignInPathBytes :UInt32 = 256;
# Longest `SignInRequest.target` (path and query), in bytes.
const maxSignInTargetBytes :UInt32 = 8192;
# Most header fields on one `SignInRequest`, and separately on its
# `SignInResponse`.
const maxSignInHeaders :UInt32 = 64;
# Largest total UTF-8 bytes of header names and values on one
# `SignInRequest`, and separately on its `SignInResponse`.
const maxSignInHeaderBytes :UInt32 = 32768;
# Largest `SignInRequest.body` the host forwards, in bytes (1 MiB); a longer
# browser request is refused with `413` before the guest sees it.
const maxSignInRequestBodyBytes :UInt32 = 1048576;
# Largest `SignInResponse.body` the host serves, in bytes (8 MiB); a longer
# answer is refused with `502`.
const maxSignInResponseBodyBytes :UInt32 = 8388608;
# Most fields on one `SignInForm`.
const maxSignInFormFields :UInt32 = 16;
# Most options on one `SignInField`.
const maxSignInFieldOptions :UInt32 = 64;
# Longest text on one `SignInForm` (each label, message, name and value), in
# bytes.
const maxSignInFormTextBytes :UInt32 = 1024;
# Most request headers a `[[webhooks]]` row keeps; a delivery also carries
# `content-type`, so it holds at most one more.
const maxWebhookHeaders :UInt32 = 16;
# Longest `[[webhooks]]` name, in bytes.
const maxWebhookNameBytes :UInt32 = 32;
# Longest kept request header value, in bytes.
const maxWebhookHeaderValueBytes :UInt32 = 8192;
# Largest `WebhookResponse.body`, in bytes.
const maxWebhookResponseBytes :UInt32 = 262144;
# Longest a `[[webhooks]]` row may give its plugin to answer a request, in
# milliseconds.
const maxWebhookResponseMs :UInt32 = 10000;
# Longest `ProvisionGrant.token`, in bytes.
const maxProvisionTokenBytes :UInt32 = 4096;
# Longest `ProvisionedSecret.value`, in bytes.
const maxProvisionSecretBytes :UInt32 = 1024;
# Most credentials one `Provisioned` returns.
const maxProvisionSecrets :UInt32 = 16;
# Largest `Provisioned.settingsJson` and `ProvisionRequest.inputsJson`, in
# bytes.
const maxProvisionSettingsBytes :UInt32 = 16384;
# Most lines in `Provisioned.summary`.
const maxProvisionSummaryLines :UInt32 = 8;
# Longest line of `Provisioned.summary`, in bytes.
const maxProvisionSummaryLineBytes :UInt32 = 200;
# Largest `KvNamespace` metadata JSON text in bytes.
const maxKvMetadataBytes :UInt32 = 1024;
# Most entries in each list of a `NetworkGrant` (fetch hosts, TCP
# destinations, network settings).
const maxNetworkGrantEntries :UInt32 = 256;
# Longest `Bindings.hostEnv` value, in bytes; a longer variable is left out.
const maxHostEnvValueBytes :UInt32 = 8192;
# Longest `Bindings.hostFiles` file, in bytes; a larger file is left out.
const maxHostFileBytes :UInt32 = 16384;
# Most bytes of all `Bindings.hostFiles` contents together; files past it
# are left out.
const maxHostFilesTotalBytes :UInt32 = 32768;
# Most entries in `Bindings.hostFiles`.
const maxHostFileEntries :UInt32 = 64;
# Longest database subscription channel name (`DbCommitNotice.channel`,
# `subscribe` channels), in bytes.
const maxSubscriptionChannelBytes :UInt32 = 32;
# Most channels one `AdapterDatabaseSession.subscribe` names.
const maxSubscriptionChannels :UInt32 = 16;
# Most `commitNotices` on one `AdapterExecuteRequest`.
const maxCommitNoticesPerRequest :UInt32 = 16;
# Most `locks` (and most `skipLockedStatements`) on one
# `AdapterExecuteRequest`.
const maxTxnLocksPerRequest :UInt32 = 16;
# Longest transaction lock name (`AdapterExecuteRequest.locks`), in bytes.
const maxTxnLockNameBytes :UInt32 = 64;
# Longest wait one `AdapterDatabaseSession.awaitNotifications` may ask for,
# in milliseconds; a longer `waitMs` is shortened to this.
const maxNotificationWaitMs :UInt32 = 30000;
# Most identifiers one `MetadataProvider.editions` call asks about.
const maxMetadataEditionIds :UInt32 = 50;
# Most editions one `MetadataEditionGroup` lists.
const maxMetadataGroupEditions :UInt32 = 64;
# Most identifiers in one `MetadataEditionGroup.workIdentifiers` or
# `otherIdentifiers`.
const maxMetadataGroupIdentifiers :UInt32 = 512;
# Most identifiers one `MetadataProvider.passages` call sends: the identifiers
# of one work's editions and of the work itself.
const maxPassageIds :UInt32 = 64;
# Most language tags one `MetadataProvider.passages` call asks for.
const maxPassageLanguages :UInt32 = 8;
# Most passages one `MetadataProvider.passages` reply carries.
const maxPassages :UInt32 = 8;
# Longest passage text, in UTF-8 bytes.
const maxPassageBytes :UInt32 = 65536;
# Longest `MetadataPassage.sourceUrl`, `title` or `revision`, in UTF-8 bytes.
const maxPassageFieldBytes :UInt32 = 2048;
# Most `PersonId` entries one `MetadataProvider.person` call sends.
const maxPersonIds :UInt32 = 16;
# Most work identifiers one `MetadataProvider.person` call sends.
const maxPersonWorkIds :UInt32 = 32;
# Most language tags one `MetadataProvider.person` call asks for.
const maxPersonLanguages :UInt32 = 8;
# Most biographies, and most pictures, one `MetadataProvider.person` reply
# carries.
const maxPersonEntries :UInt32 = 8;
# Longest biography text, in UTF-8 bytes.
const maxBiographyBytes :UInt32 = 32768;
# Longest address, revision, title, name or credit in a
# `MetadataProvider.person` call or reply, in UTF-8 bytes.
const maxPersonFieldBytes :UInt32 = 2048;
# Longest `PersonBiography.sourceName`, `PersonPicture.sourceName` and
# `PersonPicture.licence`, in UTF-8 bytes.
const maxPersonLabelBytes :UInt32 = 128;
# Plugin `databaseMigrations` is a startup-time scalar (not a stream). Count is
# `maxListPage`. Each SQL text is `maxScalarBytes`. Ops-per-migration, total
# operations across the registration, and the aggregate UTF-8 bytes of ids +
# SQL have dedicated caps so a jailed guest cannot force unbounded host
# allocation before semantic proof. `maxPluginMigrationRegistrationBytes` is
# id+SQL text only; `maxPluginMigrationTotalOps` bounds the structural object
# graph (2048: enough for realistic histories, including 256 migrations of ~8
# ops or 8 migrations at the per-migration cap, and far below 256×256).

# Maximum already-separated operations in one plugin-owned migration.
const maxPluginMigrationOps :UInt32 = 256;
# Maximum already-separated operations across one `databaseMigrations` registration.
const maxPluginMigrationTotalOps :UInt32 = 2048;
# Maximum aggregate UTF-8 bytes of plugin migration ids plus SQL in one `databaseMigrations` registration.
const maxPluginMigrationRegistrationBytes :UInt32 = 262144;

# Negotiable `rpcFeatures` wire names (see `PluginDescribe.rpcFeatures`).

# Guest honors scalar / stream-window / list-page caps (`rpc.scalarLimits`).
const featureScalarLimits :Text = "rpc.scalarLimits";
# Media moves through transferred `ByteRange` / `ByteSource` streams (`rpc.streams`).
const featureStreams :Text = "rpc.streams";
# Guest implements server-side `Destination.copy` (`storage.copy`).
const featureStorageCopy :Text = "storage.copy";
# Guest implements `Destination.move` (`storage.move`).
const featureStorageMove :Text = "storage.move";
# Guest implements `Destination.moveMany` (`storage.moveMany`).
const featureStorageMoveMany :Text = "storage.moveMany";
# Guest enforces object identity in the provider delete operation. One that
# cannot tell until it asks the instance's service declares it and answers
# `deleteIfMatch` with `unsupported` where the service does not enforce it.
const featureStorageDeleteIfMatch :Text = "storage.deleteIfMatch";
# Guest implements `Destination.deleteMany` (`storage.deleteMany`).
const featureStorageDeleteMany :Text = "storage.deleteMany";
# Guest implements `Destination.headMany` (`storage.headMany`).
const featureStorageHeadMany :Text = "storage.headMany";
# Guest enforces `WriteOptions.ifMatch` / `ifNoneMatch` (`storage.conditionalWrite`).
const featureStorageConditionalWrite :Text = "storage.conditionalWrite";
# Guest enforces `WriteOptions.ifMatch` / `ifNoneMatch` by writing, then
# checking and withdrawing its write when another got in first
# (`storage.checkedWrite`); a reader may briefly see the losing write.
const featureStorageCheckedWrite :Text = "storage.checkedWrite";
# Guest implements `Destination.changes` (`storage.changes`).
const featureStorageChanges :Text = "storage.changes";
# Guest implements `Destination.translateKeys` (`storage.translateKeys`).
const featureStorageTranslateKeys :Text = "storage.translateKeys";
# Guest enforces `MoveOptions.ifSourceMatch` on `Destination.move` itself:
# it moves only the listed object and refuses a changed source with
# `conflict` (`storage.conditionedMove`). Where it cannot rename atomically
# it may copy the listed bytes to the target, keep the source and still
# answer `conflict`, so a caller must expect a published target after a
# conflict. Without it a host that needs the guarantee copies and then
# calls `deleteIfMatch`.
const featureStorageConditionedMove :Text = "storage.conditionedMove";

# Guest-advertised caps for `rpc.scalarLimits`; never above the file constants.
struct ScalarLimits {
  # Largest scalar the guest accepts; at most `maxScalarBytes`.
  maxScalarBytes @0 :UInt32;
  # Largest `ByteSource.pull` window; at most `maxStreamWindowBytes`.
  maxStreamWindowBytes @1 :UInt32;
  # Largest list page; at most `maxListPage`.
  maxListPage @2 :UInt32;
}

# `code` is a snake_case string (`not_found`, `invalid_cursor`, …). Unknown
# codes are forwarded as-is; SDKs surface them as PluginErrorCode.unknown
# while retaining the raw wire code.
struct PluginError {
  # Stable snake_case error code (see `PluginErrorCode`).
  code @0 :Text;
  # Human-readable detail; never contains secrets.
  message @1 :Text;
  # Structured extras as one JSON object (`limitExceeded` carries `limit`,
  # `cap` and `used`; engine failures carry `engineCode`). Empty when none.
  details @2 :Text;
}

# Full metadata of one stored object.
struct ObjectMetadata {
  # Object key.
  key @0 :Text;
  # Object size in bytes.
  size @1 :UInt64;
  # MIME type; empty when unknown.
  contentType @2 :Text;
  # Backend entity tag; empty when unsupported.
  etag @3 :Text;
  # Raw SHA-256 digest (32 bytes) or empty when unknown.
  sha256 @4 :Data;
  # Last modification time, UTC unix milliseconds; zero when unknown.
  modifiedAtMs @5 :UInt64;
  # Backend object version id (versioned buckets); empty when none.
  versionId @6 :Text;
  # Opaque change signature: an unchanged value means the object has not
  # changed. Backend-defined (a local file's inode, size, mtime and ctime;
  # an S3 ETag and version id). Empty when the backend has none.
  signature @7 :Text;
}

# Compact object entry in a list page.
struct ObjectInfo {
  # Object key.
  key @0 :Text;
  # Object size in bytes.
  size @1 :UInt64;
  # Backend entity tag; empty when unsupported or not requested
  # (`ListOptions.withSignatures`).
  etag @2 :Text;
  # Last modification time, UTC unix milliseconds; zero when unknown or not
  # requested.
  modifiedAtMs @3 :UInt64;
  # Backend object version id; empty when none or not requested.
  versionId @4 :Text;
  # Opaque change signature, as `ObjectMetadata.signature`; empty when
  # unsupported or not requested.
  signature @5 :Text;
}

# Paging options for `Destination.list`.
struct ListOptions {
  # Only keys starting with this prefix; empty lists everything.
  prefix @0 :Text;
  # Opaque cursor from a previous `ListPage.nextCursor`; empty starts over.
  cursor @1 :Text;
  # Requested page size; clamped to `maxListPage`. `0` means guest default.
  limit @2 :UInt32;
  # Hint: fill `etag`, `modifiedAtMs`, `versionId` and `signature` on each
  # entry. `ListPage.signaturesIncluded` says whether the guest did.
  withSignatures @3 :Bool;
  # Hint: only objects modified at or after this time (UTC unix
  # milliseconds); zero lists everything. `ListPage.modifiedSinceApplied`
  # says whether the guest filtered; when it did not, the page is unfiltered.
  modifiedSinceMs @4 :UInt64;
}

# One page of `Destination.list` results.
struct ListPage {
  # Objects in this page, in backend order.
  objects @0 :List(ObjectInfo);
  # Cursor for the next page; empty when exhausted.
  nextCursor @1 :Text;
  # True when every entry carries the signature fields the backend has
  # (`ListOptions.withSignatures` honoured).
  signaturesIncluded @2 :Bool;
  # True when the guest left out objects modified before
  # `ListOptions.modifiedSinceMs`. False means the page is unfiltered.
  modifiedSinceApplied @3 :Bool;
}

# Half-open byte window `[offset, offset + length)`.
struct ByteRange {
  # First byte offset.
  offset @0 :UInt64;
  # Number of bytes; `0` reads to the end.
  length @1 :UInt64;
}

# Options for `Destination.get`.
struct ReadOptions {
  # Byte range to read; an all-zero range reads the whole object.
  range @0 :ByteRange;
}

# Options for `Destination.put`.
struct WriteOptions {
  # MIME type to record; empty when unknown.
  contentType @0 :Text;
  # Expected body length in bytes; `0` when unknown (chunked).
  contentLength @1 :UInt64;
  # Expected raw SHA-256 digest; empty skips verification.
  sha256 @2 :Data;
  # Destination-side stage-and-publish. Empty means a one-shot put.
  commitToken @3 :Text;
  # When true, `put` stages remotely and does not publish until `commit`.
  stageOnly @4 :Bool;
  # Conditional write (`storage.conditionalWrite`): publish only while the
  # stored object's `etag` equals this value, else fail with `conflict`.
  # Empty means unconditional. A staged put checks it at `commit`.
  ifMatch @5 :Text;
  # Conditional write (`storage.conditionalWrite`): publish only when no
  # object exists at the key, else fail with `conflict`.
  ifNoneMatch @6 :Bool;
}

# Summary of a stored (or committed) object.
struct PutResult {
  # Object key written.
  key @0 :Text;
  # Bytes persisted.
  bytesWritten @1 :UInt64;
  # Backend entity tag; empty when unsupported.
  etag @2 :Text;
  # Raw SHA-256 digest of the stored bytes; empty when not computed.
  sha256 @3 :Data;
  # Modification time of the stored object, UTC unix milliseconds; zero when
  # unknown.
  modifiedAtMs @4 :UInt64;
  # Version id of the stored object; empty when none.
  versionId @5 :Text;
  # Change signature of the stored object (`ObjectMetadata.signature`), so
  # the host can recognise its own write in a later listing; empty when none.
  signature @6 :Text;
  # True when a conditional write (`ifMatch` / `ifNoneMatch`) was kept by a
  # probe before an unconditional write rather than enforced by the service,
  # as on an S3-compatible endpoint that ignores write conditions. A writer
  # between the probe and the write can be overwritten, so the host reports
  # the write as not atomic. False for plain writes and enforced conditions.
  conditionCheckedFirst @7 :Bool;
}

# Summary of a server-side copy.
struct CopyResult {
  # Bytes copied.
  bytesCopied @0 :UInt64;
}

# Options for `Destination.move` and `Destination.moveMany`. Fields are only
# ever appended.
struct MoveOptions {
  # Fail with `conflict` instead of replacing an object at the target key.
  noOverwrite @0 :Bool;
  # `move` only: move only while the source's `etag` equals this value,
  # else fail with `conflict`. Empty skips the check.
  ifSourceMatch @1 :Text;
}

# Summary of `Destination.move`.
struct MoveResult {
  # True when the backend moved atomically (a rename): no reader saw the
  # object at both keys or at neither.
  atomic @0 :Bool;
  # True when the source was already gone and the target present, as when
  # a move is repeated after a restart. The move counts as done.
  alreadyMoved @1 :Bool;
}

# One source and target key.
struct KeyPair {
  # Source object key (or source prefix).
  from @0 :Text;
  # Target object key (or target prefix).
  to @1 :Text;
}

# What `Destination.moveMany` moves.
struct MoveManyTarget {
  union {
    # Explicit moves, at most `maxBatchKeys`. Each is independent.
    pairs @0 :List(KeyPair);
    # Every object under `prefix.from` moves under `prefix.to`, keeping the
    # rest of its key. Paged through `MoveManyRequest.cursor`.
    prefix @1 :KeyPair;
  }
}

# Argument of `Destination.moveMany`. Fields are only ever appended.
struct MoveManyRequest {
  # Explicit pairs or a prefix.
  target @0 :MoveManyTarget;
  # Prefix form: `MoveManyPage.nextCursor` from the previous call; empty
  # starts. Ignored for `pairs`.
  cursor @1 :Text;
  # Prefix form: objects to move in this call, clamped to `maxBatchKeys`;
  # zero means guest default.
  limit @2 :UInt32;
  # Overwrite rule applied to every move (`ifSourceMatch` is ignored).
  options @3 :MoveOptions;
}

# Outcome for one key of a batch call.
struct KeyOutcome {
  # The key this outcome is for (the source key for moves).
  key @0 :Text;
  # Failure for this key; an empty `code` means it succeeded.
  error @1 :PluginError;
}

# One page of `Destination.moveMany` progress.
struct MoveManyPage {
  # Outcomes in request order. A prefix move done in one step (a folder
  # rename) may report a single outcome keyed by the source prefix.
  results @0 :List(KeyOutcome);
  # Prefix form: cursor for the next call; empty when every object moved.
  nextCursor @1 :Text;
  # True when every move in this page was atomic.
  atomic @2 :Bool;
  # Objects moved in this page (a folder rename counts what it carried
  # when known, else the outcomes).
  objectsMoved @3 :UInt64;
}

# Result of `Destination.deleteMany`.
struct DeleteManyResult {
  # One outcome per requested key, in request order. A missing key succeeds.
  results @0 :List(KeyOutcome);
}

# Result of `Destination.headMany`.
struct HeadManyResult {
  # One probe per requested key, in request order.
  objects @0 :List(HeadOk);
}

# Success payload of `Destination.translateKeys`.
struct TranslateKeysResult {
  # One translated key per requested host key, in request order: the key
  # the guest stores that host key under. Each is a relative key with no
  # empty, `.` or `..` segment.
  keys @0 :List(Text);
}

# Argument of `Destination.changes`. Fields are only ever appended.
struct ChangesRequest {
  # `ChangesPage.cursor` from the previous call. Empty asks for the current
  # position: the page carries a cursor and no changes.
  cursor @0 :Text;
  # Requested changes per page, clamped to `maxChangesPage`; zero means
  # guest default.
  limit @1 :UInt32;
}

# What happened to an object in a change feed. Unknown codes are kept and
# treated as `changed`.
enum ObjectChangeKind {
  # Something changed; probe the key to learn what.
  changed @0;
  # The object was created or rewritten.
  upserted @1;
  # The object was removed.
  removed @2;
}

# One entry of a change feed.
struct ObjectChange {
  # Object key, relative to the destination root.
  key @0 :Text;
  # What happened to it.
  kind @1 :ObjectChangeKind;
  # Listing fields after the change when the feed carries them (signature
  # fields may be empty); empty for `removed`.
  info @2 :ObjectInfo;
}

# One page of `Destination.changes`.
struct ChangesPage {
  # Changes since the request's cursor, oldest first. A key may repeat.
  changes @0 :List(ObjectChange);
  # Cursor for the next call; never empty.
  cursor @1 :Text;
  # True when more changes are ready now; call again with `cursor`.
  more @2 :Bool;
  # False when the feed may have missed changes since the request's cursor
  # (an overflowed watcher, expired queue retention, a restart): the host
  # backs it with a full listing. True means these are all the changes.
  complete @3 :Bool;
  # True when this running guest produces the feed itself (a filesystem
  # watcher) and stopping it would lose changes, so the host keeps it awake
  # while `complete` stays true. Durable feeds (a notification queue) leave
  # it false. The host honours it only from the first-party storage plugins
  # it starts on demand.
  liveWatch @4 :Bool;
  # True when the destination has no change feed, or its feed is off (an
  # object store without a notification queue, a `local` instance with
  # `watch` off). The page then carries no changes and `complete` is false;
  # the host lists the destination on its regular schedule instead of
  # treating the page as a gap that needs a listing at once.
  feedOff @5 :Bool;
}

# Guest identity and negotiation surface returned by `describe()`.
struct PluginDescribe {
  # ABI version the guest speaks; must equal `apiVersion`.
  apiVersion @0 :UInt32;
  # Stable plugin id (`[a-z][a-z0-9_]{0,63}`).
  id @1 :Text;
  # Human-readable name for UI lists.
  displayName @2 :Text;
  # Negotiable feature names the guest supports (see `feature*` constants).
  rpcFeatures @3 :List(Text);
  # Guest caps when `rpc.scalarLimits` is advertised.
  scalarLimits @4 :ScalarLimits;
  # Exported entrypoints, triggers, and bindings the guest implements. The
  # host rejects anything wider than the manifest and the operator grant.
  capabilities @5 :PluginCapabilities;
  # Portal Accounts connect mode for storefronts.
  portalAuthMode @6 :PortalAuthMode;
  # Env var name operators may set for password helpers; never required for
  # Accounts UI connect. Empty when the guest accepts none.
  passwordEnvVar @7 :Text $optional;
  # Alternate ids accepted for config / CLI targeting.
  aliases @8 :List(Text);
  # UI sort weight among peers of the same family; lower sorts first.
  sortKey @9 :UInt32;
  # Portal brand colors and icon URL; `brand.id` is empty when the guest has
  # no brand and the host renders a neutral fallback.
  brand @10 :Brand;
  # Discoverable config option groups for source UIs.
  configOptions @11 :List(ConfigOption);
  # Embedded CLI schema (same shape as `PluginCli.describe`); empty when unused.
  cli @12 :CliSchema;
  # Catalog behaviours a storefront declares so the host can use any store
  # for catalog search without naming it; all false for other kinds.
  catalog @13 :CatalogCapabilities;
  # Work kinds and edition carriers the plugin lists and fetches; required
  # for storefronts and metadata providers, empty lists for every other
  # kind (see `MediaSupport`).
  media @14 :MediaSupport;
}

# Marks a scalar field whose zero value (empty `Text` / `Data`, numeric `0`,
# or the first member of an enum when that is `unknown`) means "absent". SDK
# projections surface it as optional (`?` / `NotRequired` / `Option`) and
# codecs map the zero value both ways.
annotation optional @0xc4d1e2f3a5b60718 (field) :Void;

# Marks a `UInt64` field whose values pass 2^53, the largest whole number a
# JavaScript `number` holds exactly. The TypeScript SDK surfaces it as
# `bigint`; the Rust and Python integers are exact already.
annotation exact @0xd8a3f0b6c2917e45 (field) :Void;

# Bookclerk-as-IdP relying-party template. Plugins declare callback path and
# client id; the host materializes `oidc_clients` rows and remains the AS.
# `originConfigKey` is a dotted config path (e.g. integrations.audiobookshelf.base_url).
struct OidcClientTemplate {
  # OIDC client id the host materializes.
  clientId @0 :Text;
  # Name shown on consent / admin screens.
  displayName @1 :Text;
  # Redirect URI path relative to the integration origin.
  callbackPath @2 :Text;
  # When true, the client uses PKCE without a client secret.
  publicClient @3 :Bool;
  # Scopes granted by default.
  defaultScopes @4 :List(Text);
  # When true, the AS issues refresh tokens to this client.
  issueRefreshToken @5 :Bool;
  # Dotted config path holding the client's origin URL.
  originConfigKey @6 :Text;
}

# Success payload of `Oidc.clients`.
struct OidcClientsOk {
  # Client templates; empty when the plugin is not a relying party.
  clients @0 :List(OidcClientTemplate);
}

# Result union of `Oidc.clients`.
struct OidcClientsReply {
  union {
    # Success: OIDC client templates.
    ok @0 :OidcClientsOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Plugin-specific extensible config. Not a substitute for typed ABI fields.
struct ExtensibleConfig {
  # Version of `payload`'s schema, owned by the plugin.
  schemaVersion @0 :UInt32;
  # Media type of `payload` (e.g. `application/json`).
  mediaType @1 :Text;
  # Bounded encoded payload; at most `maxConfigPayloadBytes`.
  payload @2 :Data;
}

# Host-granted bindings for one `PluginWorker.open` (`env` in the Workers
# idiom). OS paths, FDs, and sockets are transport-private. Capability fields
# are null when the manifest does not declare (or the operator did not grant)
# the binding.
struct Bindings {
  # `CONFIG`: granted plugin settings (operator `[vars]` plus the family
  # settings table) as `application/json`; at most `maxConfigPayloadBytes`.
  config @0 :ExtensibleConfig;
  # `SECRETS`: granted secret values as `application/json`; empty payload
  # when the manifest declares no `[secrets]`.
  secrets @1 :ExtensibleConfig;
  # Database-adapter bootstrap for the `databaseAdapter` entrypoint. First-party
  # host-managed adapters receive host-private connect params in `config`;
  # third-party adapters receive this typed bootstrap (and an empty `config`).
  adapter @2 :DatabaseAdapterConfig;
  # `EVENTS`: outbox publisher; null unless `[[events.producers]]` is granted.
  events @3 :EventPublisher;
  # Named plugin-owned `[[databases]]` bindings: each entry is an isolated
  # database provisioned by the active adapter, separate from the Bookclerk
  # library and from every other plugin. Empty when the manifest declares none.
  databases @4 :List(NamedDatabase);
  # Host cancellation for the whole invocation (fence / lease loss).
  cancel @5 :Cancellation;
  # `WORK_FS`: host-granted object storage for durable plugin files (work
  # filesystem); null unless `[work_fs]` is granted. Job input/output travel on
  # `JobRunner.job(controller)`, never here.
  storage @6 :Destination;
  # Named `[[queues.producers]]` bindings: one host-served producer per
  # binding, each sending into the queue the row names. Empty when the
  # manifest declares none.
  queues @7 :List(NamedQueue);
  # Named `[[kv_namespaces]]` bindings: one host-served durable namespace per
  # binding, scoped to this plugin. Empty when the manifest declares none.
  kv @8 :List(NamedKv);
  # `SOCKETS`: host-brokered outbound WebSockets that stay open while the
  # guest sleeps; null unless `[sockets]` is declared and granted.
  sockets @9 :Sockets;
  # `NOTIFY`: raises the notification types the plugin declares in
  # `[[notifications.types]]` and takes a notifier's delivery reports; null
  # when it declares neither types nor `[notifier].delivery_reports`.
  notify @10 :NotificationRaiser;
  # `NETWORK`: what the operator granted this plugin's network, including
  # the destination each network setting names and whether it is approved,
  # so a guest can tell an unapproved destination from an unreachable one.
  network @11 :NetworkGrant;
  # `ORIGIN`: the library itself, for a relay `ingress` plugin to send the
  # public requests it carries to; null unless the plugin is the library's
  # active relay ingress.
  origin @12 :Origin;
  # `AI`: runs models other plugins serve; null unless `[ai]` names the
  # tasks the plugin calls and the operator granted them.
  ai @13 :AiRunner;
  # `WEBHOOKS`: the instance's inbound webhooks, their URLs and the
  # deliveries the host stored; null unless `[[webhooks]]` is declared and
  # granted.
  webhooks @14 :Webhooks;
  # `HOST_ENV`: the `[capabilities.host_env]` names the operator approved,
  # each with the value of the host variable `BOOKCLERK_PLUGIN_<ID>__<NAME>`;
  # a name whose variable is unset (or longer than `maxHostEnvValueBytes`)
  # is left out. Sorted by `key`; empty when none is declared or approved.
  hostEnv @15 :List(HostValue);
  # `HOST_FILES`: the contents of the `[capabilities.host_files]` files the
  # operator approved, read by the host at open. `key` is the path as the
  # manifest writes it (a granted folder contributes the regular UTF-8 files
  # directly inside it, as `<folder>/<file>`). Unreadable, non-UTF-8 or oversized files are left out; see
  # `maxHostFileBytes`, `maxHostFilesTotalBytes` and `maxHostFileEntries`.
  # Sorted by `key`; empty when none is declared or approved.
  hostFiles @16 :List(HostValue);
  # Named `[[buckets]]` bindings: each is the part of one storage destination
  # under the prefix the operator chose for it. Keys are relative to that
  # prefix; the host refuses keys that would leave it, and serves only
  # `head`, `list`, `get`, `put` (not staged) and `delete` (every other
  # `Destination` method answers `unsupported`). Empty when the manifest
  # declares none or the operator has not mapped a binding.
  buckets @17 :List(NamedBucket);
  # Named `[[metrics.datasets]]` bindings: each writes custom metrics data
  # points into one dataset (Workers Analytics Engine's `writeDataPoint`).
  # Empty when the manifest declares none or the operator did not grant
  # the binding.
  metricsDatasets @18 :List(NamedMetricsDataset);
  # Consent scopes the operator approved, each as plugin.toml's rows ask for
  # it (`activity.progress.identity:read`), so a guest can turn a feature off
  # when the scope it needs was refused (`env.EVENTS.granted(scope)`). The
  # host enforces them either way. Sorted; empty when none is approved.
  scopes @19 :List(Text);
  # `ACTIVITY`: what patrons do with books, to look up and to change on their
  # behalf; null unless `[bindings.activity.*]` is declared and the operator
  # approved at least one of its scopes. `scopes` says which.
  activity @20 :Activity;
  # `PATRONS`: the library's patrons, and links between them and accounts
  # elsewhere; null unless `[bindings.patrons]` is declared and the operator
  # approved it.
  patrons @21 :Patrons;
  # `LIBRARY`: the books the library knows, their downloads and who has them;
  # null unless `[bindings.library.*]` is declared and the operator approved
  # at least one of its scopes. `scopes` says which.
  library @22 :Library;
  # `DISCOVER`: books in the stores, and what the library recommends to a
  # patron; null unless `[bindings.discover.*]` is declared and the operator
  # approved at least one of its scopes.
  discover @23 :Discover;
}

# One read-only value the host hands a guest: a `HOST_ENV` variable or a
# `HOST_FILES` file.
struct HostValue {
  # The variable's short name, or the file's manifest path.
  key @0 :Text;
  # The variable's value, or the file's UTF-8 contents.
  value @1 :Text;
}

# The network grant in effect for one `PluginWorker.open`. Read-only
# feedback: the host enforces the grant whatever the guest does with this.
struct NetworkGrant {
  # True when the grant allows outbound connections; false for `deny`.
  outbound @0 :Bool;
  # Fetch destinations in effect, as `plugin.toml` `domains` entries
  # (`host`, `*.host`, `host:port`, or `*` for any public host), including
  # approved setting destinations; at most `maxNetworkGrantEntries`.
  domains @1 :List(Text);
  # Raw TCP destinations in effect, as `host:port` (IPv6 in brackets), one
  # per granted port; at most `maxNetworkGrantEntries`.
  tcp @2 :List(Text);
  # One entry per `[[settings]]` entry that declares `network`, in
  # declaration order; at most `maxNetworkGrantEntries`.
  settings @3 :List(SettingNetworkGrant);
}

# How a setting's destination is reached.
enum SettingNetworkKind {
  # HTTP requests through `fetch`.
  fetch @0;
  # A raw TCP socket (`connect()` or the native socket proxy).
  tcp @1;
}

# Where a network setting's destination stands.
enum SettingGrantState {
  # The operator approved the destination the current value names.
  approved @0;
  # The current value names a destination the operator has not approved
  # yet; connections to it are refused with `networkNotGranted`.
  pending @1;
  # The setting is empty and names no destination.
  unset @2;
  # The value names no valid destination; see `SettingNetworkGrant.error`.
  invalid @3;
}

# One network setting and the destination its value names.
struct SettingNetworkGrant {
  # The setting key.
  key @0 :Text;
  # Whether the plugin fetches the destination or opens a socket to it.
  network @1 :SettingNetworkKind;
  # The destination as the consent form shows it: `scheme://host:port` for
  # a fetch, `host:port` for TCP (IPv6 in brackets); empty when `state` is
  # `unset` or `invalid`.
  destination @2 :Text $optional;
  # Where the destination stands.
  state @3 :SettingGrantState;
  # Why the value names no destination, when `state` is `invalid`.
  error @4 :Text $optional;
}

# Exported entrypoints returned by `PluginWorker.open`. One capability per
# `plugin.toml` `entrypoints` entry / trigger; null when not exported. The host
# refuses an entrypoint the manifest or operator grant did not allow.
struct Entrypoints {
  # `[[events.consumers]]` trigger: `event(batch)` handler.
  eventConsumer @0 :EventConsumer;
  # `[triggers] jobs` trigger: `job(controller)` handler.
  jobRunner @1 :JobRunner;
  # `storefront` entrypoint.
  storefront @2 :ContentSource;
  # `storage` entrypoint.
  storage @3 :Destination;
  # `databaseAdapter` entrypoint.
  databaseAdapter @4 :Database;
  # `remoteLibrary` entrypoint.
  remoteLibrary @5 :RemoteLibrary;
  # `cli` entrypoint.
  cli @6 :PluginCli;
  # `oidc` entrypoint.
  oidc @7 :Oidc;
  # `[[queues.consumers]]` trigger: `queue(batch)` handler.
  queueConsumer @8 :QueueConsumer;
  # `[triggers] crons` trigger: `scheduled(controller)` handler.
  scheduledHandler @9 :ScheduledHandler;
  # `metadata` entrypoint.
  metadata @10 :MetadataProvider;
  # `mediaDownload` entrypoint.
  mediaDownload @11 :MediaDownloader;
  # `[sockets]` handler: messages and closes on host-brokered sockets.
  socketHandler @12 :SocketHandler;
  # `metadataFiles` entrypoint.
  metadataFiles @13 :MetadataFiles;
  # `notifier` entrypoint.
  notifier @14 :Notifier;
  # `ingress` entrypoint.
  ingress @15 :Ingress;
  # `ai` entrypoint.
  ai @16 :AiModels;
  # `[[webhooks]]` handler: called after the host stores deliveries.
  webhookHandler @17 :WebhookHandler;
  # `provisioning` entrypoint: guided setup.
  provisioning @18 :Provisioning;
  # `observabilityDestination` entrypoint: logs, traces and metrics out.
  observabilityDestination @19 :ObservabilityDestination;
}

# Result union of `PluginWorker.open`.
struct EntrypointsReply {
  union {
    # Success: exported entrypoint capabilities.
    ok @0 :Entrypoints;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Durable command envelope (not a domain event). Command payload schema
# version and checkpoint schema versions are independent of the plugin ABI.
# The envelope itself is not persisted as opaque bytes across ABI majors.
# Idempotency keys are scoped to (account, plugin, commandType) until a
# terminal fenced outcome is committed.
struct JobInvocation {
  # Schema version of `payloadJson`, owned by the command type.
  payloadSchemaVersion @0 :UInt32;
  # Unique id of this invocation attempt.
  invocationId @1 :Text;
  # Command type the handler dispatches on.
  commandType @2 :Text;
  # Command payload (JSON); at most `maxScalarBytes`.
  payloadJson @3 :Text;
  # Caller idempotency key scoped to (account, plugin, commandType).
  idempotencyKey @4 :Text;
  # Failure retry counter, starting at 1.
  attempt @5 :UInt32;
  # Trace correlation id; empty when none.
  correlationId @6 :Text;
  # Id of the event or command that caused this one; empty when none.
  causationId @7 :Text;
  # UTC Unix milliseconds. Host fence/lease is authoritative; this hint must
  # not outlive the fence (clock skew across VPS nodes).
  deadlineUnixMs @8 :UInt64;
  # Checkpoint persisted by a prior `SuspendedOutcome`; empty on first run.
  checkpointJson @9 :Text;
  # Schema version of `checkpointJson`.
  checkpointSchemaVersion @10 :UInt32;
  # Resume ordinal; distinct from failure `attempt`.
  invocationSequence @11 :UInt32;
  # Optional step identifier for multi-step commands.
  stepId @12 :Text;
}

# Job finished successfully.
struct CompletedOutcome {
  # Short human summary.
  message @0 :Text;
  # Bytes produced, when meaningful.
  bytesCopied @1 :UInt64;
}

# Job failed transiently; the host reschedules it.
struct RetryableOutcome {
  # Short human reason.
  message @0 :Text;
  # Earliest retry time; `0` lets the host choose.
  retryAfterUnixMs @1 :UInt64;
}

# Job failed permanently; no retry.
struct RejectedOutcome {
  # Short human reason.
  message @0 :Text;
}

# Job observed cancellation and stopped.
struct CancelledOutcome {
  # Short human note.
  message @0 :Text;
}

# Job released the process and asks to be resumed later.
struct SuspendedOutcome {
  # Bounded checkpoint to replay on resume; at most `maxCheckpointBytes`.
  checkpointJson @0 :Text;
  # Schema version of `checkpointJson`.
  checkpointSchemaVersion @1 :UInt32;
  # Earliest resume time.
  wakeAtUnixMs @2 :UInt64;
}

# Terminal or suspended result of `JobRunner.job`.
struct JobOutcome {
  union {
    # Finished successfully.
    completed @0 :CompletedOutcome;
    # Transient failure; retry later.
    retryable @1 :RetryableOutcome;
    # Permanent failure.
    rejected @2 :RejectedOutcome;
    # Stopped on cancellation.
    cancelled @3 :CancelledOutcome;
    # Released with a checkpoint.
    suspended @4 :SuspendedOutcome;
  }
}

# Domain event (not a job). Outbox-produced, at-least-once, idempotent consume.
struct DomainEvent {
  # Unique event id (outbox row identity).
  eventId @0 :Text;
  # Dotted event type (e.g. `library.title.added`).
  eventType @1 :Text;
  # Schema version of `payload`, owned by the event type.
  schemaVersion @2 :UInt32;
  # When the producer observed the fact.
  occurredAtUnixMs @3 :UInt64;
  # Account scope; empty for host-wide events.
  accountId @4 :Text;
  # Trace correlation id; empty when none.
  correlationId @5 :Text;
  # Id of the command or event that caused this one; empty when none.
  causationId @6 :Text;
  # Consumer-side idempotency key; stable across redeliveries.
  deduplicationKey @7 :Text;
  # Delivery counter, starting at 1.
  deliveryAttempt @8 :UInt32;
  # Encoded event payload; at most `maxEventPayloadBytes`.
  payload @9 :Data;
  # Append-only. Resume a prior EventResult.suspended.
  checkpointJson @10 :Text;
  # Schema version of `checkpointJson`.
  checkpointSchemaVersion @11 :UInt32;
  # Resume ordinal; distinct from `deliveryAttempt`.
  invocationSequence @12 :UInt32;
  # True when this delivery resumes a prior suspension.
  resumePending @13 :Bool;
  # Append-only. Producer plugin id; empty when unknown.
  source @14 :Text;
}

# Event handled; the host marks it delivered.
struct EventAck {
  # Placeholder; the struct carries no data.
  dummy @0 :Void;
}

# Redeliver later.
struct EventRetry {
  # Earliest redelivery time; `0` lets the host choose.
  retryAtUnixMs @0 :UInt64;
  # Short human reason.
  reason @1 :Text;
}

# Event rejected; the host records the reason and stops delivering.
struct EventReject {
  # Short human reason.
  reason @0 :Text;
}

# Event moved to the dead-letter queue for operator review.
struct EventDeadLetter {
  # Short human reason.
  reason @0 :Text;
}

# Append-only. Mirrors job SuspendedOutcome; event handlers persist a
# bounded checkpoint and release the process until wakeAtUnixMs. Optional
# wake-on-matching-event fields (empty = timestamp-only).
struct EventSuspended {
  # Bounded checkpoint to replay on resume; at most `maxCheckpointBytes`.
  checkpointJson @0 :Text;
  # Schema version of `checkpointJson`.
  checkpointSchemaVersion @1 :UInt32;
  # Earliest resume time.
  wakeAtUnixMs @2 :UInt64;
  # Also wake when an event of this type arrives; empty disables.
  wakeOnEventType @3 :Text;
  # JSON filter applied to matching wake events; empty matches all.
  wakeOnFilterJson @4 :Text;
}

# Per-event outcome inside an `EventConsumer.event` batch reply.
struct EventResult {
  union {
    # Handled.
    ack @0 :EventAck;
    # Redeliver later.
    retry @1 :EventRetry;
    # Stop delivering.
    reject @2 :EventReject;
    # Park for operator review.
    deadLetter @3 :EventDeadLetter;
    # Released with a checkpoint.
    suspended @4 :EventSuspended;
  }
}

# One `EventConsumer.event` delivery: at most `maxListPage` events, each
# bounded by `maxEventPayloadBytes` / `maxCheckpointBytes`.
struct EventBatch {
  # Events in delivery order; the reply carries one `EventResult` per entry.
  events @0 :List(DomainEvent);
}

# Result union of `EventConsumer.event`. `ok` has exactly one entry per
# `EventBatch.events` entry, in order; a short list is a host-side error and
# the missing tail is retried.
struct EventBatchReply {
  union {
    # Success: per-event outcomes.
    ok @0 :List(EventResult);
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Request of `EventPublisher.read`: one page of past outbox events, oldest
# first. Only types the instance's consented `[[events.consumers]]` rows
# subscribe to are returned, through the same schema-version and filter match
# as delivery, and only back to `[events].retention_days`.
struct EventReadRequest {
  # Opaque cursor from an earlier `EventReadPage.cursor`; empty starts at
  # `sinceUnixMs`. At most `maxEventCursorBytes`. Set at most one of `after`
  # and `sinceUnixMs`.
  after @0 :Text;
  # UTC Unix milliseconds to start from when `after` is empty; zero starts at
  # the oldest retained event.
  sinceUnixMs @1 :UInt64;
  # Event types to return; empty means every consented subscription. Each
  # entry must be a consented subscription type; at most `maxListPage`.
  types @2 :List(Text);
  # Most events to return; zero means `maxListPage`. At most `maxListPage`.
  limit @3 :UInt32;
}

# Success payload of `EventPublisher.read`.
struct EventReadPage {
  # Matching events in outbox order. `deliveryAttempt` is zero and
  # `deduplicationKey` is the event id: a read is not a delivery, so dedupe
  # on `eventId`.
  events @0 :List(DomainEvent);
  # Opaque position after the last event scanned; pass it as `after` to
  # continue. Empty only when nothing was scanned and the request had no
  # cursor. At most `maxEventCursorBytes`.
  cursor @1 :Text;
  # True when more events may follow: the page filled or the host's scan
  # budget ran out before the newest event.
  more @2 :Bool;
  # Ids of the events on this page whose delivery to this plugin expired
  # unleased: the events the instance missed.
  expiredEventIds @3 :List(Text);
  # True when the start position is older than `[events].retention_days`, so
  # events before the retained window may be gone.
  truncated @4 :Bool;
}

# Result union of `EventPublisher.read`.
struct EventReadReply {
  union {
    # Success: one page.
    ok @0 :EventReadPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Everything one `JobRunner.job` invocation may touch. Capabilities are
# host-served; the guest never sees OS paths or sockets.
struct JobController {
  # Durable command envelope.
  invocation @0 :JobInvocation;
  # Job input objects.
  input @1 :Source;
  # Job output object store.
  output @2 :Destination;
  # Progress reporter (host coalesces frequent updates).
  progress @3 :ProgressSink;
  # Host cancellation probe for this job (fence / lease).
  cancel @4 :Cancellation;
}

# Success payload of `Destination.head`.
struct HeadOk {
  # Whether the object exists.
  found @0 :Bool;
  # Object metadata; meaningful only when `found`.
  meta @1 :ObjectMetadata;
}

# Result union of `Destination.head`.
struct HeadReply {
  union {
    # Success: head probe outcome.
    ok @0 :HeadOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.list`.
struct ListReply {
  union {
    # Success: one list page.
    ok @0 :ListPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `Destination.get`.
struct GetOk {
  # Object metadata.
  meta @0 :ObjectMetadata;
  # Streamed object bytes.
  body @1 :ByteSource;
}

# Result union of `Destination.get`.
struct GetReply {
  union {
    # Success: object metadata and body stream.
    ok @0 :GetOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.put` / `Destination.commit`.
struct PutReply {
  union {
    # Success: stored object summary.
    ok @0 :PutResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.copy`.
struct CopyReply {
  union {
    # Success: copy summary.
    ok @0 :CopyResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.move`.
struct MoveReply {
  union {
    # Success: how the move was done.
    ok @0 :MoveResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.moveMany`.
struct MoveManyReply {
  union {
    # Success: per-key outcomes and the continuation.
    ok @0 :MoveManyPage;
    # Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.deleteMany`.
struct DeleteManyReply {
  union {
    # Success: per-key outcomes.
    ok @0 :DeleteManyResult;
    # Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.headMany`.
struct HeadManyReply {
  union {
    # Success: one probe per key.
    ok @0 :HeadManyResult;
    # Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.translateKeys`.
struct TranslateKeysReply {
  union {
    # Success: one translated key per host key.
    ok @0 :TranslateKeysResult;
    # Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Destination.changes`.
struct ChangesReply {
  union {
    # Success: one page of changes.
    ok @0 :ChangesPage;
    # Typed failure; `invalid_cursor` means the cursor expired and the host
    # starts over with a full listing.
    err @1 :PluginError;
  }
}

# Result union of `methods without a success payload`.
struct EmptyReply {
  union {
    # Success: no payload.
    ok @0 :Void;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `ByteSource.pull`.
struct PullOk {
  # Next bytes; may be shorter than requested.
  chunk @0 :Data;
  # True when the stream is exhausted after `chunk`.
  done @1 :Bool;
}

# Result union of `ByteSource.pull`.
struct PullReply {
  union {
    # Success: one stream window.
    ok @0 :PullOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `Source.open`.
struct OpenOk {
  # Object metadata.
  meta @0 :ObjectMetadata;
  # Streamed object bytes.
  body @1 :ByteSource;
}

# Result union of `Source.open`.
struct OpenReply {
  union {
    # Success: object metadata and body stream.
    ok @0 :OpenOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `PluginWorker.describe`.
struct DescribeReply {
  union {
    # Success: plugin identity.
    ok @0 :PluginDescribe;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `JobRunner.job`.
struct HandleReply {
  union {
    # Success: job outcome.
    ok @0 :JobOutcome;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Typed liveness report.
struct HealthOk {
  # True when the guest is healthy enough for traffic.
  ok @0 :Bool;
  # Short human status line; empty when none.
  detail @1 :Text;
}

# Result union of `health`.
struct HealthReply {
  union {
    # Success: health status.
    ok @0 :HealthOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Database.openSession`.
struct AdapterSessionReply {
  union {
    # Success: opened `AdapterDatabaseSession` capability.
    ok @0 :AdapterDatabaseSession;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `guest database opens`.
struct GuestDatabaseReply {
  union {
    # Success: opened `GuestDatabase` capability.
    ok @0 :GuestDatabase;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Transferred readable byte stream. The capability *is* the stream; callers
# pull bounded windows. Abort is capability drop / RPC cancel. A failed pull
# MUST set `err` — never a successful empty EOF.
interface ByteSource {
  # Pull the next window of bytes. `done = true` on the final chunk.
  pull @0 (
      maxBytes :UInt32  # Upper bound for this window; at most `maxStreamWindowBytes`.
  ) -> (result :PullReply);
}

# Success payload of `Origin.fetch`: the library's response head and its
# streamed body.
struct OriginResponse {
  # HTTP status code, 100 to 599.
  status @0 :UInt16;
  # Response header fields in order, at most `maxOriginHeaders` and
  # `maxOriginHeaderBytes`; repeated names (`set-cookie`) stay separate.
  headers @1 :List(OriginHeader);
  # Response body; read to `done`. Null when the response has no body.
  body @2 :ByteSource;
}

# Result union of `Origin.fetch`.
struct OriginFetchReply {
  union {
    # Success: the library answered (any HTTP status).
    ok @0 :OriginResponse;
    # Typed failure: the request was refused before the library saw it
    # (`invalid_params`) or the library is unavailable.
    err @1 :PluginError;
  }
}

# Object store the host writes acquired media into (`output.*` plugins).
# Keys are relative object paths; the plugin owns the physical layout.
interface Destination {
  # Metadata probe. `found = false` is a success, not `not_found`.
  head @0 (
      key :Text  # Object key to probe.
  ) -> (result :HeadReply);
  # Page through objects under a prefix; at most `maxListPage` per page.
  list @1 (
      options :ListOptions  # Prefix, cursor, and page size.
  ) -> (result :ListReply);
  # Open an object (or a byte range of it) for reading.
  get @2 (
      key :Text,  # Object key to read.
      options :ReadOptions  # Optional byte range.
  ) -> (result :GetReply);
  # Store an object from a transferred byte stream.
  put @3 (
      key :Text,  # Object key to write.
      body :ByteSource,  # Streamed object bytes.
      options :WriteOptions  # Content type, length, digest, staging.
  ) -> (result :PutReply);
  # Server-side copy (requires `storage.copy`).
  copy @4 (
      from :Text,  # Source object key.
      to :Text  # Destination object key.
  ) -> (result :CopyReply);
  # Remove an object; deleting a missing key is a success.
  delete @5 (
      key :Text  # Object key to remove.
  ) -> (result :EmptyReply);
  # Finalize a destination-side staged object. Staging itself is `put` with
  # `stageOnly = true`; bytes must stream into destination-managed temp/multipart
  # storage, never a complete local spool on host/adapter/broker/guest.
  commit @6 (
      key :Text,  # Object key that was staged.
      commitToken :Text  # Token from `WriteOptions.commitToken`.
  ) -> (result :PutReply);
  # Discard a staged object without publishing it.
  abortStage @7 (
      key :Text,  # Object key that was staged.
      commitToken :Text  # Token from `WriteOptions.commitToken`.
  ) -> (result :EmptyReply);
  # Move one object (requires `storage.move`). Repeating a finished move
  # succeeds with `alreadyMoved`.
  move @8 (
      from :Text,  # Source object key.
      to :Text,  # Target object key.
      options :MoveOptions  # Overwrite and source preconditions.
  ) -> (result :MoveReply);
  # Move a set of objects or a whole prefix (requires `storage.moveMany`).
  # Paged and safe to repeat.
  moveMany @9 (
      request :MoveManyRequest  # Pairs or prefix, cursor, and options.
  ) -> (result :MoveManyReply);
  # Remove up to `maxBatchKeys` objects (requires `storage.deleteMany`).
  deleteMany @10 (
      keys :List(Text)  # Object keys to remove.
  ) -> (result :DeleteManyReply);
  # Probe up to `maxBatchKeys` objects (requires `storage.headMany`).
  headMany @11 (
      keys :List(Text)  # Object keys to probe.
  ) -> (result :HeadManyReply);
  # Keys changed since a cursor (requires `storage.changes`). A hint for
  # what to read; a scheduled listing stays the backstop.
  changes @12 (
      request :ChangesRequest  # Cursor and page size.
  ) -> (result :ChangesReply);
  # Translate up to `maxBatchKeys` host keys into the keys the guest stores
  # them under (requires `storage.translateKeys`). A host key is `/`-joined
  # segments, none empty, `.`, `..` or holding a backslash or a control character.
  # The same host key must always translate to the same key. Without the
  # feature the host stores each host key as written.
  translateKeys @13 (
      keys :List(Text)  # Host keys to translate.
  ) -> (result :TranslateKeysReply);
  # Remove only the named object identity, using a provider-enforced condition
  # or immutable version id (requires `storage.deleteIfMatch`). A
  # guest over a remote service never checks first and then deletes
  # unconditionally: where the service cannot enforce the identity, it answers
  # `unsupported` for every key, present or not, and removes nothing.
  deleteIfMatch @14 (
      key :Text,  # Object key.
      etag :Text  # Nonempty identity from a previous listing or probe.
  ) -> (result :EmptyReply);
}

# Read-only byte source for job inputs (not a storefront).
interface Source {
  # Open an object for streaming reads.
  open @0 (
      key :Text  # Object key to open.
  ) -> (result :OpenReply);
}

# Host-side progress reporter handed to job handlers.
interface ProgressSink {
  # Report progress; the host coalesces frequent updates.
  report @0 (
      percent :Float32,  # Completion in `[0, 100]`.
      message :Text  # Short human-readable status line.
  ) -> (result :EmptyReply);
}

# Transport cancellation. SDKs project this into a locally created AbortSignal
# (AbortSignal is not a serializable Workers RPC value).
interface Cancellation {
  # Non-blocking check; `true` once the host has fenced the invocation.
  poll @0 () -> (cancelled :Bool);
}

# `[triggers] jobs` handler (`Entrypoints.jobRunner`); runs one durable command.
interface JobRunner {
  # Run one command invocation to a terminal or suspended outcome. Named
  # database bindings come from `Bindings.databases` at `open`, not per job.
  job @0 (
      controller :JobController  # Envelope plus host-served capabilities.
  ) -> (result :HandleReply);
}

# `[[events.consumers]]` handler (`Entrypoints.eventConsumer`). Delivery is
# at-least-once; consumers must be idempotent on `deduplicationKey`.
interface EventConsumer {
  # Deliver one ordered batch of domain events.
  event @0 (
      batch :EventBatch  # Events in delivery order.
  ) -> (result :EventBatchReply);
}

# `EVENTS` binding: host-served outbox publisher granted through
# `Bindings.events`. Event types must be listed in `[[events.producers]]`.
interface EventPublisher {
  # Append one event to the outbox (idempotent on `deduplicationKey`).
  publish @0 (
      event :PluginEvent  # Event to publish.
  ) -> (result :PublishReply);
  # Read one page of past outbox events this instance subscribes to, oldest
  # first, to catch up after a gap (`env.EVENTS.read`).
  read @1 (
      request :EventReadRequest  # Where to start, which types, how many.
  ) -> (result :EventReadReply);
}

# One named plugin-owned database binding delivered on `Bindings.databases`.
struct NamedDatabase {
  # Binding name from `plugin.toml` `[[databases]]`.
  name @0 :Text;
  # Isolated typed SQL session for this binding (plugin-owned schema).
  database @1 :GuestDatabase;
}

# `[triggers] crons` handler (`Entrypoints.scheduledHandler`), the Workers
# `scheduled(controller)` trigger. Each fire is delivered at least once;
# a fire that throws is retried with backoff, keeping `scheduledTime` and
# `fireId`, so handlers dedupe on `fireId`.
interface ScheduledHandler {
  # Run one cron fire to completion.
  scheduled @0 (
      controller :ScheduledController,  # The fire being delivered.
      cancel :Cancellation  # Fires once the host cancels the fire (fence loss or operator cancel); null from hosts that predate it.
  ) -> (result :EmptyReply);
}

# `[[queues.consumers]]` handler (`Entrypoints.queueConsumer`). Delivery is
# at-least-once; consumers must be idempotent on `QueueMessage.id`.
interface QueueConsumer {
  # Deliver one ordered batch of messages from one queue.
  queue @0 (
      batch :QueueBatch  # Messages in delivery order.
  ) -> (result :QueueBatchReply);
}

# Queue producer binding: host-served send into the queue a
# `[[queues.producers]]` row names, granted through `Bindings.queues`.
interface QueueProducer {
  # Send one message.
  send @0 (
      message :QueueSendMessage  # Body, encoding, and delay.
  ) -> (result :QueueSendReply);
  # Send up to `maxListPage` messages in order; `delaySeconds` applies to
  # every message that carries no delay of its own.
  sendBatch @1 (
      messages :List(QueueSendMessage),  # Messages in send order.
      delaySeconds :UInt32  # Default delay for the batch.
  ) -> (result :QueueSendReply);
}

# One named queue producer delivered on `Bindings.queues`.
struct NamedQueue {
  # Binding name from `plugin.toml` `[[queues.producers]]`.
  name @0 :Text;
  # Queue the binding sends to.
  queue @1 :Text;
  # Host-served producer for that queue.
  producer @2 :QueueProducer;
}

# Durable key/value namespace: a Workers `KVNamespace`-shaped binding the host
# serves from the library database, scoped to the plugin and the namespace a
# `[[kv_namespaces]]` row names, granted through `Bindings.kv`. Values live in
# the library, so an instance moved to another host reads its own keys.
interface KvNamespace {
  # Read one key; `found = false` when absent or expired.
  get @0 (
      key :Text  # Key, at most `maxKvKeyBytes` UTF-8 bytes.
  ) -> (result :KvGetReply);
  # Write one key, replacing any previous value and metadata.
  put @1 (
      key :Text,  # Key, at most `maxKvKeyBytes` UTF-8 bytes.
      value :Data,  # Value, at most the namespace's `max_value_bytes`.
      options :KvPutOptions  # Expiration and metadata.
  ) -> (result :KvPutReply);
  # Delete one key; a missing key is not an error.
  delete @2 (
      key :Text  # Key to delete.
  ) -> (result :KvDeleteReply);
  # List keys in lexical order, one page at a time.
  list @3 (
      options :KvListOptions  # Prefix, cursor, and page size.
  ) -> (result :KvListReply);
}

# One bucket binding delivered on `Bindings.buckets`.
struct NamedBucket {
  # Binding name from `plugin.toml` `[[buckets]]`.
  name @0 :Text;
  # The destination's objects under the operator's prefix.
  bucket @1 :Destination;
}

# `[[metrics.datasets]]` binding: writes custom metrics data points.
# The host checks each point against the `maxDataPoint*` limits, keeps an
# equitable sample past `dataPointsPerMinute`, and aggregates the kept
# points into OTLP metrics named `<dataset>.<double name>` with the blobs
# as attributes. Points are written only while observability collects
# metrics; otherwise the call succeeds and keeps nothing.
interface MetricsDataset {
  # Write data points, in order. A point past a per-point limit refuses
  # the whole call (`invalid_params`) and writes none; points past
  # `maxDataPointsPerInvocation` refuse it with `limit_exceeded`.
  writeDataPoints @0 (
      points :List(DataPoint)  # Points to write, at most `maxDataPointsPerInvocation`.
  ) -> (result :WriteDataPointsReply);
}

# One metrics dataset binding delivered on `Bindings.metricsDatasets`.
struct NamedMetricsDataset {
  # Binding name from `plugin.toml` `[[metrics.datasets]]`.
  name @0 :Text;
  # The dataset's writer.
  dataset @1 :MetricsDataset;
}

# One named durable namespace delivered on `Bindings.kv`.
struct NamedKv {
  # Binding name from `plugin.toml` `[[kv_namespaces]]`.
  name @0 :Text;
  # Namespace the binding is scoped to.
  namespace @1 :Text;
  # Host-served namespace.
  kv @2 :KvNamespace;
}

# Host-brokered outbound WebSockets, granted through `Bindings.sockets`.
#
# The guest asks for a socket; a broker the host runs for the plugin
# instance dials it under the plugin's network grant and keeps it open while
# the guest sleeps, in the manner of hibernatable Workers WebSockets. Each
# incoming message wakes the guest and arrives on
# `Entrypoints.socketHandler`. Heartbeat pairs declared at connect are
# answered by the broker without waking the guest, and a heartbeat set with
# `setHeartbeat` is sent by the broker on its own timer.
interface Sockets {
  # Open a socket; it is owned by the plugin instance, not this invocation.
  connect @0 (
      request :SocketConnectRequest  # Target, subprotocols, headers, heartbeats.
  ) -> (result :SocketConnectReply);
  # Send one message on an open socket.
  send @1 (
      socket :Text,  # Socket id from `connect` or `list`.
      frame :SocketFrame  # Message, at most `maxSocketFrameBytes`.
  ) -> (result :EmptyReply);
  # Close a socket; closing an unknown or closed socket is not an error.
  close @2 (
      socket :Text,  # Socket id.
      code :UInt16,  # WebSocket close code; zero sends 1000.
      reason :Text  # Close reason, at most 123 UTF-8 bytes.
  ) -> (result :EmptyReply);
  # Replace the attachment the host keeps for a socket.
  setAttachment @3 (
      socket :Text,  # Socket id.
      attachment :Data  # Opaque bytes, at most `maxSocketAttachmentBytes`.
  ) -> (result :EmptyReply);
  # The instance's open sockets, for a guest that just woke.
  list @4 () -> (result :SocketListReply);
  # Set, replace or stop the heartbeat the broker sends on a socket while the
  # guest sleeps. A WebSocket only: a `tls://` stream and a socket into the
  # library (`Origin.connect`) refuse it.
  setHeartbeat @5 (
      socket :Text,  # Socket id.
      heartbeat :SocketHeartbeat  # What to send, how often, and what answers it.
  ) -> (result :EmptyReply);
}

# Guest handler for host-brokered sockets (`Entrypoints.socketHandler`).
interface SocketHandler {
  # One message arrived on an open socket.
  message @0 (
      event :SocketMessage  # Socket, frame, and attachment.
  ) -> (result :SocketMessageReply);
  # A socket closed, by the remote side, the network, or the host.
  closed @1 (
      event :SocketClosed  # Socket, close code, and attachment.
  ) -> (result :EmptyReply);
}

# The library, as a relay `ingress` plugin reaches it (`Bindings.origin`,
# `ORIGIN` in the Workers idiom). The plugin turns each request its provider
# delivers into a `fetch` and streams the response back. The host treats
# every request as the `tunnel` transport: public `https`, never loopback,
# with the client address the plugin reports.
interface Origin {
  # Serve one request; the response body streams as the library writes it.
  fetch @0 (
      request :OriginRequest,  # Method, target, headers, client address.
      body :ByteSource  # Request body; null when the request has none.
  ) -> (result :OriginFetchReply);
  # Open a WebSocket to the library for one upgrade request the provider
  # delivers. An accepted upgrade becomes a socket in the instance's
  # `Bindings.sockets`: its messages arrive on `Entrypoints.socketHandler`
  # and the plugin answers with `Sockets.send` and `Sockets.close`, as on
  # any socket it dialed. Needs `[sockets]`. These sockets count toward
  # `maxOriginSocketsPerInstance`, not `maxSocketsPerInstance`.
  connect @1 (
      request :OriginRequest,  # A `GET` with `upgrade: websocket`.
      attachment :Data  # Initial attachment, at most `maxSocketAttachmentBytes`.
  ) -> (result :OriginConnectReply);
}

# A public address provider (`Entrypoints.ingress`): the one `ingress`
# family instance the library runs. A relay provider carries traffic to
# `Bindings.origin`; a direct provider keeps a DNS name pointing at this
# install.
interface Ingress {
  # Bring the public address up; answers the origin it serves.
  start @0 () -> (result :IngressStartReply);
  # Whether the public address is serving now.
  health @1 () -> (result :IngressHealthReply);
  # Take the public address down; stopping a stopped one is not an error.
  stop @2 () -> (result :EmptyReply);
}

# Guided setup (`Entrypoints.provisioning`). The host collects a
# short-lived grant from the operator (a pasted API token, or an OAuth access
# token), opens the instance with `Invocation.purpose = provision` and hands
# the grant over. The plugin creates what it needs at the provider and
# returns settings and narrowly scoped credentials; the host checks them
# against `[provisioning] outputs` and the pinned settings schema, writes the
# settings, seals the credentials and drops the grant.
interface Provisioning {
  # Create (or, when `CONFIG` holds earlier outputs, update or rotate) what
  # the instance needs.
  provision @0 (
      request :ProvisionRequest  # The grant and the operator's choices.
  ) -> (result :ProvisionReply);
  # Remove what `provision` created. Removing what is already gone is not an
  # error.
  deprovision @1 (
      request :DeprovisionRequest  # A grant, or none to use stored secrets.
  ) -> (result :EmptyReply);
}

# `observabilityDestination` entrypoint: sends one signal's batches to one
# observability platform, in the manner of a Cloudflare Workers
# observability destination. The host taps its own logs, traces and
# metrics after redaction, buffers them in memory per destination and
# signal, and calls one handler per batch; the plugin only sends. A batch
# is OTLP in the encoding the plugin's `[observability] encoding` asked
# for. The host owns retries: `ObservabilityOutcome.retry` is sent again
# after its wait (or the host's backoff), and every other outcome ends the
# batch. Each call may run `observabilityCallDeadlineMs`.
interface ObservabilityDestination {
  # Liveness / readiness probe: credentials and reachability.
  health @0 () -> (result :HealthReply);
  # Send one batch of log records (`signal = logs`).
  logs @1 (
      batch :ObservabilityBatch  # OTLP logs and their attempt.
  ) -> (result :ObservabilityReply);
  # Send one batch of spans (`signal = traces`).
  traces @2 (
      batch :ObservabilityBatch  # OTLP traces and their attempt.
  ) -> (result :ObservabilityReply);
  # Send one batch of metric data points (`signal = metrics`).
  metrics @3 (
      batch :ObservabilityBatch  # OTLP metrics and their attempt.
  ) -> (result :ObservabilityReply);
  # Answer a read-only SQL query over what a local store keeps
  # (`[observability] store = true`); other destinations answer
  # `unsupported`.
  query @4 (
      request :ObservabilityQuery  # The SQL and the time range it reads.
  ) -> (result :ObservabilityQueryReply);
  # Hand over the rows a local store holds in memory, for a query another
  # node's store runs: the host asks every other live replica of the
  # store, so the last minutes from every node show at once. A store
  # whose rows do not fit `maxBytes` writes them to its files instead and
  # answers `pagedOut`; other destinations answer `unsupported`.
  hotRows @5 (
      request :ObservabilityHotRequest  # The tables and the time range.
  ) -> (result :ObservabilityHotReply);
  # Keep one batch of plugins' custom data points as written
  # (`signal = dataPoints`), for a local store: the body is an OTLP logs
  # request in which every log record is one point, an event named
  # `bookclerk.data_point`. Other destinations answer `unsupported`.
  dataPoints @6 (
      batch :ObservabilityBatch  # The points and their attempt.
  ) -> (result :ObservabilityReply);
  # Receive one batch of finished units of work (`signal = tail`), for a
  # tail consumer the settings' `tail_consumers` name: the body is a JSON
  # array of tail items, each one web request, job, event delivery,
  # scheduled pass or plugin call with the logs and exceptions recorded
  # while it ran, already redacted. Other destinations answer
  # `unsupported`.
  tail @7 (
      batch :ObservabilityBatch  # The tail items and their attempt.
  ) -> (result :ObservabilityReply);
}

# Host-served inbound webhooks, granted through `Bindings.webhooks`.
#
# The host serves each `[[webhooks]]` row at a secret URL under the
# library's public origin, checks every request against the row's body cap,
# rate limit and signature rule, stores it and answers at once. The guest
# takes stored deliveries with `pull` and settles them with `ack`, in the
# manner of a Cloudflare Queues HTTP pull consumer: a pulled delivery stays
# leased until acknowledged, retried, or its visibility timeout ends.
interface Webhooks {
  # The URL an outside service should call for one webhook.
  url @0 (
      name :Text  # `[[webhooks]]` name.
  ) -> (result :WebhookUrlReply);
  # Lease up to `batchSize` stored deliveries, oldest first.
  pull @1 (
      request :WebhookPullRequest  # Webhook, batch size, visibility timeout.
  ) -> (result :WebhookPullReply);
  # Acknowledge finished deliveries and offer retried ones again at once.
  ack @2 (
      request :WebhookAckRequest  # Webhook and lease ids.
  ) -> (result :EmptyReply);
}

# Guest handler for inbound webhooks (`Entrypoints.webhookHandler`).
interface WebhookHandler {
  # The host stored deliveries for one webhook; the guest pulls them.
  delivered @0 (
      event :WebhookDelivered  # Webhook and how many wait.
  ) -> (result :EmptyReply);
  # Answer one request to a webhook whose row sets `respond`. The host has
  # checked the request's size, rate and signature, holds the caller's
  # connection open and sends back what the guest returns; it does not store
  # the request, so nothing is offered again when this fails.
  respond @1 (
      request :WebhookRequest  # The request, and when the host stops waiting.
  ) -> (result :WebhookRespondReply);
}

# Storefront content source (not byte Source). Every method takes and
# returns typed structs from the "Typed method payloads" section.
interface ContentSource {
  # Connect an account (password or one-shot OAuth).
  login @0 (
      params :LoginParams  # Credentials, marketplace, callback wiring.
  ) -> (result :LoginReply);
  # One page of one account's library scan pass (see `ScanPage`).
  scan @1 (
      params :ScanParams  # Account, cursor, sync token, credential.
  ) -> (result :ScanReply);
  # Download and decrypt one title, streaming each file to the host.
  fetchTitle @2 (
      params :FetchTitleParams  # Title, credentials, and fetch options.
  ) -> (result :FetchTitleReply);
  # Enumerate accounts the guest knows about.
  listAccounts @3 () -> (result :SourceAccountsReply);
  # Begin an interactive OAuth login; returns a session id.
  loginStart @4 (
      params :LoginParams  # Same shape as `login`; host fills callback IPC.
  ) -> (result :LoginStartReply);
  # Finish an interactive OAuth login started by `loginStart`.
  loginComplete @5 (
      params :LoginCompleteParams  # Session id from `loginStart`.
  ) -> (result :LoginReply);
  # Free-text storefront catalog search.
  searchCatalog @6 (
      params :SearchCatalogParams  # Query, region, paging, sort, facet.
  ) -> (result :CatalogHitsReply);
  # Related-title expansion from a seed title.
  expandCandidates @7 (
      params :ExpandCandidatesParams  # Seed identity fields and limit.
  ) -> (result :CatalogHitsReply);
  # Purchase link / price hint for one title.
  purchaseHint @8 (
      params :PurchaseHintParams  # Identity fields and price flag.
  ) -> (result :PurchaseHintReply);
  # Current storefront deals.
  listDeals @9 (
      params :ListDealsParams  # Optional result cap.
  ) -> (result :CatalogHitsReply);
  # Liveness / readiness probe.
  health @10 () -> (result :HealthReply);
  # Human-readable diagnostic lines.
  diagnose @11 () -> (result :DiagnoseReply);
  # Full catalog record for one product.
  catalogDetail @12 (
      params :CatalogDetailParams  # Product id and optional ISBN.
  ) -> (result :CatalogDetailReply);
  # Undo store-side state for one account before the host deletes its
  # stored credentials (for example, deregister the device registered at
  # login). Best effort: the host revokes the account whatever this returns.
  revokeAccount @13 (
      params :RevokeAccountParams  # Account id and its stored credentials.
  ) -> (result :EmptyReply);
  # Purchase links / price hints for several titles in one call, so a guest
  # whose backend prices many products per request makes one request for a
  # page of cards. A guest that cannot batch answers each query as
  # `purchaseHint` would, and marks the ones it had no time for
  # `incomplete`.
  purchaseHints @14 (
      params :PurchaseHintsParams  # The titles to price, in order.
  ) -> (result :PurchaseHintsReply);
  # The audio quality one account would download for each of several
  # titles today, so the host can tell when a better file than the one it
  # holds is on offer. Asked only of guests that declare
  # `CatalogCapabilities.qualityOffers`; it must not license or download.
  qualityOffers @15 (
      params :QualityOffersParams  # Account, credentials, and title ids.
  ) -> (result :QualityOffersReply);
  # Refresh one account's sign-in now when its access token expires within
  # `refreshWithinMs`, and say until when it is good. The install that keeps
  # a single-keeper account calls this ahead of expiry, so the libraries it
  # shares the account with get the new sign-in before the old one lapses.
  # It must not download or license. The SDK default answers `unsupported`.
  refreshCredentials @16 (
      params :RefreshCredentialsParams  # Account, credentials, and window.
  ) -> (result :RefreshCredentialsReply);
  # Answer one browser request of a sign-in started by `loginStart`. The
  # host serves `LoginParams.signIn.path` on the library's own origin and
  # hands every request under it here, in the manner of a Workers `fetch`
  # handler; the guest answers with the page, a redirect, or the "you can
  # close this tab" page once it holds what `loginComplete` needs. The SDK
  # default answers `unsupported`.
  loginRequest @17 (
      params :SignInRequest  # Session id plus the browser request.
  ) -> (result :SignInResponseReply);
  # Every book of one series the store lists, by the store's own series id
  # (`SeriesEntry.storeSeriesId`), with the series' own text. Asked only of a
  # store that declares `CatalogCapabilities.seriesListing`; the SDK default
  # answers `unsupported`.
  listSeries @18 (
      params :ListSeriesParams  # Store series id, name hint, region, page.
  ) -> (result :EntityListingReply);
  # The books the store lists for one contributor, by the store's own id for
  # them (`Credit.storeContributorId`), with the store's biography and photo.
  # Asked only of a store that declares
  # `CatalogCapabilities.contributorListing`; the SDK default answers
  # `unsupported`.
  listContributor @19 (
      params :ListContributorParams  # Store contributor id, hints, page.
  ) -> (result :EntityListingReply);  # The feeds this install offers, given its settings: each one a ranked
  # list of books the host shows as a Discover shelf. Asked only of a store
  # that declares `CatalogCapabilities.feeds`; the SDK default answers
  # `unsupported`.
  listFeeds @20 () -> (result :FeedListReply);
  # One page of one feed, in list order. Asked only of a store that
  # declares `CatalogCapabilities.feeds`, for a `feedId` its `listFeeds`
  # named; the SDK default answers `unsupported`.
  readFeed @21 (
      params :ReadFeedParams  # Feed id, region, cursor and page size.
  ) -> (result :FeedPageReply);
  # One account holder's own state on the store for some titles: listening
  # position, finished flag, ratings and review. Asked only of a store that
  # declares `CatalogCapabilities.personalReads`; the SDK default answers
  # `unsupported`. It must not download, license or change anything.
  readPersonalState @22 (
      params :ReadPersonalStateParams  # Account, credential, titles or delta token.
  ) -> (result :ReadPersonalStateReply);
  # Save one account holder's own state on the store: the host sends only
  # fields it merged as newer than the store's (`docs/adr/store-personal-state.md`).
  # Asked only of a store that declares `CatalogCapabilities.personalWrites`,
  # and only for the fields declared there; the SDK default answers
  # `unsupported`.
  writePersonalState @23 (
      params :WritePersonalStateParams  # Account, credential, changes.
  ) -> (result :WritePersonalStateReply);
  # List the titles the account holder wants to read, a page at a time: the
  # host keeps the list and that patron's wishlist the same
  # (`docs/adr/store-personal-state.md`). Asked only of a store that
  # declares `CatalogCapabilities.wantedTitles`; the SDK default answers
  # `unsupported`.
  listWantedTitles @24 (
      params :ListWantedTitlesParams  # Account, credential, page.
  ) -> (result :WantedTitlesReply);
  # One page of a show's episodes, newest first, with what the show says of
  # itself and when to look again. The host calls it once per show for the
  # whole library, whenever the show's next check is due. Asked only of a
  # store that declares `CatalogCapabilities.episodeListing`; the SDK default
  # answers `unsupported`. It must not download an episode.
  listEpisodes @25 (
      params :ListEpisodesParams  # Show, its address, token and page.
  ) -> (result :EpisodePageReply);
}

# `remoteLibrary` entrypoint: long-running remote-library lifecycle (start /
# stop, library rescan, listening sync, external-user polling). Event delivery
# is `EventConsumer`; credential verification is `Oidc`.
interface RemoteLibrary {
  # Liveness / readiness probe.
  health @0 () -> (result :HealthReply);
  # Start background work after the host has granted bindings.
  start @1 () -> (result :EmptyReply);
  # Stop background work; the host may drop the capability afterwards.
  stop @2 () -> (result :EmptyReply);
  # Human-readable diagnostic lines.
  diagnose @3 () -> (result :DiagnoseReply);
  # Re-sync the remote library.
  scanLibrary @4 (
      params :ScanLibraryParams  # Full-rescan flag.
  ) -> (result :EmptyReply);
  # Push / pull listening progress.
  syncListening @5 () -> (result :SyncListeningReply);
  # External users the remote side observed and the host has not
  # acknowledged. Without `params.ackFollows` (hosts that predate
  # `ackEvents`) a returned user counts as delivered.
  pollEvents @6 (
      params :EventPollParams  # Whether the host acknowledges what it receives.
  ) -> (result :EventPollReply);
  # Acknowledge users a `pollEvents` reply handed over: the host has passed
  # them on, so the guest stops returning them.
  ackEvents @7 (
      params :EventAckParams  # The acknowledged users.
  ) -> (result :EmptyReply);
  # The listening sessions the remote library recorded, a page at a time,
  # for the hours on the Stats page. The host keeps the returned cursor and
  # sends it back, so each call hands over what is new or changed since. A
  # remote library that keeps no sessions leaves this out; the SDK default
  # answers `unsupported`.
  listeningSessions @8 (
      params :ListeningSessionsParams  # Where the last page ended.
  ) -> (result :ListeningSessionsReply);
}

# `cli` entrypoint: guest commands under `bookclerk plugins <id> <command>`.
interface PluginCli {
  # Declared CLI surface.
  describe @0 () -> (result :CliSchemaReply);
  # Run one plugin CLI command.
  invoke @1 (
      params :CliInvokeParams  # Command name and argument values.
  ) -> (result :CliInvokeReply);
}

# `oidc` entrypoint: relying-party client templates and credential
# verification on behalf of the host authorization server.
interface Oidc {
  # Plugin-provided OIDC AS client templates. Empty list when unused.
  clients @0 () -> (result :OidcClientsReply);
  # Verify remote credentials on behalf of the host.
  authenticateUser @1 (
      params :AuthenticateUserParams  # Username and password.
  ) -> (result :ExternalUserReply);
}

# `metadata` entrypoint: bibliographic lookups against a public catalog
# (OpenLibrary, Audnexus, ...). A provider describes what it finds as
# edition records; the host decides identity and never trusts a record to
# name an existing library row. Network access is limited to the domains the
# manifest's `[capabilities.network]` declares.
interface MetadataProvider {
  # Liveness / readiness probe.
  health @0 () -> (result :HealthReply);
  # Records for the editions the given identifiers name.
  lookup @1 (
      params :MetadataLookupParams  # Identifiers to resolve and a result cap.
  ) -> (result :MetadataRecordsReply);
  # Records matching a title and, optionally, an author.
  search @2 (
      params :MetadataSearchParams  # Title, author, language and a result cap.
  ) -> (result :MetadataRecordsReply);
  # Chapter layout of the edition the given identifiers name.
  chapters @3 (
      params :MetadataChaptersParams  # Identifiers of one edition.
  ) -> (result :MetadataChaptersReply);
  # For each asked identifier, the work it belongs to and that work's other
  # editions: the host uses it to place a print or ebook ISBN from a
  # bestseller list under a work and find the work's audio editions. A
  # provider that does not answer it keeps the default `unsupported`.
  editions @4 (
      params :MetadataEditionsParams  # Identifiers to place and carriers wanted.
  ) -> (result :MetadataEditionsReply);
  # Free-licensed text about one work, such as an encyclopedia article's
  # plot summary, found by the work's identifiers and never by its title.
  # The host embeds the text into the work's narrative vector and keeps
  # the text with its source URL, revision and licence for its credit. A
  # provider that does not answer it keeps the default `unsupported`.
  passages @5 (
      params :MetadataPassagesParams  # One work's identifiers and the languages wanted.
  ) -> (result :MetadataPassagesReply);
  # A biography and a picture of one author or narrator, found by the
  # person's own ids or through the works credited to them. A name alone
  # answers only where the source leaves one person it can be
  # (docs/adr/entity-identity.md). The host keeps each with its source and
  # licence for the credit line. A provider that does not answer it keeps
  # the default `unsupported`.
  person @6 (
      params :MetadataPersonParams  # The person's name, roles, ids and works, and the languages wanted.
  ) -> (result :MetadataPersonReply);
}

# `mediaDownload` entrypoint: downloads public media (cover images and
# storefronts' audio samples) on the host's behalf, so the host itself never
# makes an outbound request to a URL a plugin or a store supplied. The
# downloader only transports bytes: the host sniffs, decodes and re-encodes
# every body in its media worker before anything stores or serves it. Network access is limited to what the manifest's
# `[capabilities.network]` declares.
interface MediaDownloader {
  # Liveness / readiness probe.
  health @0 () -> (result :HealthReply);
  # Fetches every URL concurrently and streams each body into `sink` under
  # its index in `params.urls` (`"0"`, `"1"`, ...). The reply says, per URL,
  # whether its body was stored.
  downloadMedia @1 (
      params :MediaDownloadParams,  # URLs, media kind and the per-body byte cap.
      sink :Destination  # Host-served store that accepts only those keys.
  ) -> (result :DownloadResultsReply);
}

# `metadataFiles` entrypoint: reads and writes metadata files that sit next
# to an edition's media (sidecars such as `metadata.json`, OPF, NFO or CUE),
# one dialect per format. The plugin only converts bytes: the host reads the
# file, chooses every path and writes the result, so a dialect plugin needs
# no network or file grants. The manifest's `[metadata_files]` table names
# each dialect, the file names it reads and the fields it carries, so the
# host routes a file to a sleeping plugin without starting it.
interface MetadataFiles {
  # Liveness / readiness probe.
  health @0 () -> (result :HealthReply);
  # What one metadata file says about its edition.
  parse @1 (
      params :MetadataFileParseParams  # Dialect, file name and bytes.
  ) -> (result :MetadataFileParseReply);
  # The bytes of a metadata file with the given fields set to the record's
  # values and everything else kept from the existing file.
  render @2 (
      params :MetadataFileRenderParams  # Dialect, record, fields and existing bytes.
  ) -> (result :MetadataFileRenderReply);
}

# `notifier` entrypoint: delivers one host-rendered message to one
# destination (an email address, a chat webhook, a push subscription). The
# host decides what is worth a notification, who gets it and which instance
# carries it; the plugin only sends. Each send is one claimed `notify.send`
# job, so the host owns retries: a reply of `rate_limited`, `unavailable`,
# `deadline_exceeded` or `cancelled` is retried (`rate_limited` honouring
# `details.retryAfterMs`), any other error is a permanent failure for that
# destination.
interface Notifier {
  # Liveness / readiness probe: credentials and reachability.
  health @0 () -> (result :HealthReply);
  # Deliver one message to one destination.
  send @1 (
      params :NotifySendParams  # Message and destination.
  ) -> (result :NotifySendReply);
  # Normalise and check a personal destination's address before the host
  # saves it.
  validateDestination @2 (
      params :NotifyValidateParams  # Address document to check.
  ) -> (result :NotifyValidateReply);
  # Operator's deliverability check: send a sample the way real messages go,
  # ask checker services how it scores, and merge their findings into
  # advice. Only plugins that declare `[notifier].deliverability_check`
  # implement it (others answer `unsupported`); it may run up to
  # `deliverabilityCheckDeadlineMs`.
  checkDeliverability @3 (
      params :NotifyDeliverabilityParams  # Sample message to check.
  ) -> (result :NotifyDeliverabilityReply);
}

# `NOTIFY` binding: raises a notification type the plugin declared in
# `[[notifications.types]]`, and takes a notifier's delivery reports. The
# host router applies the administrators' routing and each patron's
# preferences; the raising plugin never learns where the notification went.
interface NotificationRaiser {
  # Raise one notification.
  raise @0 (
      params :NotifyRaiseParams  # Declared type, fields and optional patron.
  ) -> (result :NotifyRaiseReply);
  # Report what became of messages this instance sent, as its service told
  # it later (a signed webhook, a status poll). Only a notifier that declares
  # `[notifier].delivery_reports` may call it, only for the kinds it lists,
  # and only about its own instance's messages.
  report @1 (
      params :NotifyReportParams  # Reports, oldest first.
  ) -> (result :NotifyReportReply);
}

# `ai` entrypoint: serves models. The plugin lists the models it serves,
# each with one task, and runs one model on one input. The host routes
# every call (its own and other plugins' through the `AI` binding) to the
# deployed plugin that serves the named model; a model plugin never learns
# who asked. Bulk work arrives as many `run` calls from a host job, each
# within the per-call caps.
interface AiModels {
  # Liveness / readiness probe: model files present and loadable.
  health @0 () -> (result :HealthReply);
  # The models this plugin serves right now, under its current settings.
  models @1 () -> (result :AiModelsReply);
  # Run one model on one input.
  run @2 (
      params :AiRunParams  # Model name and the task's input.
  ) -> (result :AiRunReply);
}

# `AI` binding: runs a model by name, as `env.AI.run(model, input)` does on
# Cloudflare Workers. The host checks the caller's `[ai]` grant for the
# model's task, applies the call's deadline and the caller's budget, and
# forwards to the serving plugin's `AiModels.run`.
interface AiRunner {
  # Run one model on one input.
  run @0 (
      params :AiRunParams  # Model name or task alias, and the task's input.
  ) -> (result :AiRunReply);
}

# `ACTIVITY` binding: looks up and changes what patrons do with books: wishes,
# follows, progress, reading status, ratings and reviews. The host makes each
# change as the patron would, within what that patron may see, and publishes
# the event for it with this plugin as its origin. Each kind belongs to one
# consent scope (`activity.wishlist`, `activity.follows`, `activity.progress`,
# `activity.ratings`, `activity.reviews`); a call whose scope the operator did
# not approve answers `forbidden`.
interface Activity {
  # Look up entries of one kind. Needs the kind's `:read` scope.
  list @0 (
      params :ActivityQuery  # Kind, filters and page.
  ) -> (result :ActivityListReply);
  # Make one change for one patron. Needs the kind's `:write` scope. Safe to
  # repeat: a value already there answers `unchanged` and publishes nothing.
  change @1 (
      params :ActivityEdit  # The patron and the change.
  ) -> (result :ActivityChangeReply);
}

# `PATRONS` binding: the library's patrons, and links between them and accounts
# elsewhere. A link is made only by the patron, who opens a one-time address,
# signs in and confirms, so nobody can claim to be someone else.
interface Patrons {
  # The library's active patrons by name. Needs `patrons:read`.
  list @0 (
      params :PatronListParams  # Page.
  ) -> (result :PatronListReply);
  # A one-time address that links an outside account to the patron who opens
  # and confirms it. Needs `patrons:write`.
  linkUrl @1 (
      params :PatronLinkParams  # The outside account.
  ) -> (result :PatronLinkUrlReply);
  # The patron this plugin's outside account is linked to, if any. Needs
  # `patrons:write`, as it answers only for this plugin's own links.
  linked @2 (
      externalId :Text  # `PatronLinkParams.externalId` of the link.
  ) -> (result :PatronLinkedReply);
  # Remove this plugin's link of an outside account; removing one that does
  # not exist is not an error. Needs `patrons:write`.
  unlink @3 (
      externalId :Text  # `PatronLinkParams.externalId` of the link.
  ) -> (result :EmptyReply);
  # Use up a link code someone made in the web app and typed elsewhere. A
  # patron's code links the outside account to that patron; a library's code
  # says that an Administrator wants the plugin connected there. A code that
  # was used, has expired or was made for another plugin is `not_found`.
  # Needs `patrons:write`.
  redeemCode @4 (
      params :RedeemCodeParams  # The code, and who typed it.
  ) -> (result :RedeemCodeReply);
}

# `LIBRARY` binding: looks up the books the library knows, how far their
# downloads are, who has them, what their stored audio sounds like and what the
# stores say about them, and asks for a download. Each part belongs to one
# consent scope (`library.books`, `library.downloads`, `library.holdings`,
# `library.fingerprints`, `library.listings`); a call whose scope the operator
# did not approve answers `forbidden`.
interface Library {
  # Find books by words, or walk all of them. Needs `library.books:read`.
  search @0 (
      params :BookSearch  # Words, whose view, and page.
  ) -> (result :BookPageReply);
  # One book with its editions, series and people. Needs `library.books:read`.
  get @1 (
      params :BookLookup  # The book, and whose view.
  ) -> (result :LibraryBookReply);
  # The series, authors or narrators of the library's books, by name. Their
  # ids are what `ActivityFollowRef` takes. Needs `library.books:read`.
  names @2 (
      params :NameQuery  # Kind, whose view, and page.
  ) -> (result :NamePageReply);
  # How far the downloads of editions are. Needs `library.downloads:read`.
  downloads @3 (
      params :DownloadQuery  # Filters and page.
  ) -> (result :DownloadPageReply);
  # Download a book an account of the library holds. Needs
  # `library.downloads:write`. Safe to repeat: a book already downloaded or
  # waiting answers `unchanged`.
  requestDownload @4 (
      params :DownloadAsk  # The book, and for whom.
  ) -> (result :DownloadAskReply);
  # Who has which editions. Needs `library.holdings:read`.
  holdings @5 (
      params :HoldingQuery  # Filters and page.
  ) -> (result :HoldingPageReply);
  # The audio fingerprints of the copies the library stores, copy by copy.
  # Needs `library.fingerprints:read`.
  fingerprints @6 (
      params :FingerprintQuery  # The page.
  ) -> (result :FingerprintPageReply);
  # One fingerprint's bytes, a stretch at a time. Needs
  # `library.fingerprints:read`.
  fingerprint @7 (
      params :FingerprintRead  # Which one, and from where.
  ) -> (result :FingerprintBytesReply);
  # What the stores say about the editions the library's store accounts hold,
  # store by store. Needs `library.listings:read`.
  listings @8 (
      params :ListingQuery  # The page.
  ) -> (result :ListingPageReply);
}

# `DISCOVER` binding: books in the stores the library is connected to, and
# what the library recommends to a patron. Prices are never part of an answer,
# as a patron may not be allowed to see them.
interface Discover {
  # Search the stores. Needs `discover.search:read`.
  search @0 (
      params :StoreSearch  # Words, whose view, and page.
  ) -> (result :StoreBookPageReply);
  # The shelves recommended to a patron, without their books. Needs
  # `discover.shelves:read`.
  shelves @1 (
      patronId :Text  # Whose shelves.
  ) -> (result :ShelfListReply);
  # The books on one shelf. Needs `discover.shelves:read`.
  shelf @2 (
      params :ShelfQuery  # The shelf and the page.
  ) -> (result :StoreBookPageReply);
}

# Marks an enum whose wire strings (where an enum travels as `Text`, e.g.
# `PluginError.code`) are the snake_case form of the enumerant names
# (`payloadTooLarge` -> "payload_too_large").
annotation jsonEnum @0xba425910028861ab (enum) :Void;

# Stable `PluginError.code` strings. Unknown future codes are forwarded
# as-is; SDKs surface them as a local `unknown` while keeping the raw wire
# code.
enum PluginErrorCode $jsonEnum {
  # Request params failed validation or are missing required fields.
  invalidParams @0;
  # Caller is not authenticated for this method (credentials / token).
  unauthorized @1;
  # Caller is authenticated but not allowed to perform this operation.
  forbidden @2;
  # Requested account, object key, session, or row does not exist.
  notFound @3;
  # Backend or dependency is temporarily unreachable (store API, DB, ...).
  unavailable @4;
  # Method or capability is not implemented by this guest.
  unsupported @5;
  # Unexpected guest or host failure; see `PluginError.message`.
  internal @6;
  # A scalar RPC value exceeded `maxScalarBytes`.
  payloadTooLarge @7;
  # The invocation deadline elapsed before the call completed.
  deadlineExceeded @8;
  # List cursor is missing, stale, or not from this backend.
  invalidCursor @9;
  # The invocation was cancelled (host fence / guest abort).
  cancelled @10;
  # The operation conflicts with current state (conditional put, ...).
  conflict @11;
  # A negotiated database limit was exceeded (`maxResultBytes`, `maxResultRows`,
  # `maxRequestBytes`, ...). `details` names the limit, its cap and the value
  # that exceeded it.
  limitExceeded @12;
  # The backend asked the guest to slow down (HTTP 429 or its equivalent).
  # `details.retryAfterMs` says how long the host should leave this
  # backend alone, when the backend said so.
  rateLimited @13;
  # The network grant does not cover the destination. `details.destination`
  # names it, and `details.setting` names the network setting whose value
  # names it, when one does (its destination awaits the operator's approval).
  networkNotGranted @14;
  # The database rolled a read-write transaction back for a reason that a
  # fresh attempt can clear: a serialization failure (also one reported at
  # commit), a deadlock victim, or a busy writer after a confirmed rollback.
  # The transaction is over and nothing it wrote is visible; run the whole
  # transaction again.
  transactionAborted @15;
  # A commit was sent and no confirmation came back (lost connection,
  # adapter exit, expiry while committing). The transaction may or may not
  # have committed; resolve it through the operation's receipt before
  # anything is replayed. Never retry blindly.
  outcomeUnknown @16;
}

#############################################################################
# Typed method payloads
#
# Real Cap'n Proto wire structs for `describe()` identity extras, every
# `ContentSource` / `RemoteLibrary` / `Oidc` method, and the plugin CLI. Rust DTOs and
# codecs for this section are generated into `src/generated.rs`; the
# TypeScript and Python SDK types and codecs come from the same emitter.
# Scalars marked `$optional` use the zero value as "absent". Credentials are
# opaque `Data` the host seals into `encrypted_secrets`; plugin-specific
# knobs travel as `ExtensibleConfig` (`application/json`).
#############################################################################

# --- rust-generated: begin ---

# Named entrypoint a plugin exports (Cloudflare Workers named-entrypoint
# analogue). Each value is a capability the host calls over RPC; triggers on
# the default entrypoint (`event`, `job`) are declared separately.
enum Entrypoint {
  # Storefront: login, scan, fetch, catalog search (`ContentSource`).
  storefront @0;
  # Object storage destination (`Destination`).
  storage @1;
  # Library database adapter (`Database`).
  databaseAdapter @2;
  # Remote-library lifecycle: start/stop, scanLibrary, syncListening,
  # pollEvents (`RemoteLibrary`).
  remoteLibrary @3;
  # Guest CLI (`PluginCli.describe` / `PluginCli.invoke`).
  cli @4;
  # OIDC bridge: relying-party client templates and `authenticateUser`.
  oidc @5;
  # Metadata provider: `lookup`, `search` and `chapters`
  # (`MetadataProvider`).
  metadata @6;
  # Public media downloader: `downloadMedia` (`MediaDownloader`).
  mediaDownload @7;
  # Metadata file dialects: `parse` and `render` (`MetadataFiles`).
  metadataFiles @8;
  # Notification delivery: `send` and `validateDestination` (`Notifier`).
  notifier @9;
  # Public address provider: `start`, `health` and `stop` (`Ingress`).
  ingress @10;
  # Model serving: `models` and `run` (`AiModels`).
  ai @11;
  # Guided setup: `provision` and `deprovision` (`Provisioning`).
  provisioning @12;
  # Observability destination: `logs`, `traces` and `metrics`
  # (`ObservabilityDestination`).
  observabilityDestination @13;
}

# One declared event consumer: a `[[events.consumers]]` row the default
# entrypoint's `event(batch)` handler accepts.
struct EventConsumerSpec {
  # Versioned event type (snake_case, e.g. `book_acquired`).
  eventType @0 :Text;
  # Schema versions the guest can consume; never empty.
  schemaVersions @1 :List(UInt32);
  # Whether `EventResult.suspended` is supported for this type.
  supportsSuspend @2 :Bool;
}

# Typed capability declaration returned by `describe()`. The host compares
# it with `plugin.toml` and the operator grant; widening is rejected at spawn.
struct PluginCapabilities {
  # Named entrypoints the guest exports.
  entrypoints @0 :List(Entrypoint);
  # Event types the default entrypoint consumes (`event(batch)` trigger).
  consumes @1 :List(EventConsumerSpec);
  # Event types the guest may publish through its `EVENTS` binding.
  produces @2 :List(Text);
  # Command types the default entrypoint runs (`job(controller)` trigger).
  jobs @3 :List(Text);
  # Plugin-owned database binding names (`[[databases]]`).
  databases @4 :List(Text);
  # Other named bindings the guest expects on `env` (`CONFIG`, `SECRETS`,
  # `WORK_FS`, `OAUTH`, `KV`, `EVENTS`, `[[queues.producers]]` names, ...).
  bindings @5 :List(Text);
  # Queues the default entrypoint consumes (`queue(batch)` trigger).
  queueConsumers @6 :List(Text);
  # Queues the guest may send to through its `[[queues.producers]]` bindings.
  queueProducers @7 :List(Text);
  # Five-field UTC cron schedules the default entrypoint handles
  # (`scheduled(controller)` trigger, `[triggers] crons`), normalized to
  # single spaces.
  crons @8 :List(Text);
  # True when the guest declared `[sockets]`: it receives the host-brokered
  # `Sockets` binding and may export a `SocketHandler` for pushed messages.
  sockets @9 :Bool;
  # True when the guest declared `[[webhooks]]`: it receives the host-served
  # `Webhooks` binding and may export a `WebhookHandler` the host wakes when
  # it stores deliveries.
  webhooks @10 :Bool;
}

# Catalog behaviours a storefront declares in `describe()`. Catalog search
# reads them instead of special-casing plugin ids; every flag defaults to
# false, so a guest that says nothing keeps the plain behaviour.
struct CatalogCapabilities {
  # True when `catalogDetail` resolves a bare ISBN (sent in both `productId`
  # and `isbn`) to a full bibliographic record. Catalog search then asks this
  # store to fill description, narrators, runtime and genres on lean result
  # rows from any store that carry an ISBN.
  detailByIsbn @0 :Bool;
  # True when `purchaseHint` / `purchaseHints` price a query by its exact
  # ISBN (`lookup = isbn`): the answer is the store's listing of that ISBN
  # or not found, never a title match. The host then prices a card at this
  # store by the ISBNs of the card's recording before searching by title.
  priceByIsbn @1 :Bool;
  # True when `purchaseHint` / `purchaseHints` price a query by its exact
  # ASIN (`lookup = asin`), as `priceByIsbn` does for ISBNs.
  priceByAsin @2 :Bool;
  # True when `catalogDetail` resolves this store's own `productId` (an id
  # its search, expand or deals hits gave) to a full bibliographic record.
  # Catalog search then asks this store to fill lean result rows it listed
  # itself, and a book's page asks it for the editions it listed. A store
  # that leaves it false is never woken for a detail lookup by product id.
  detailByProductId @3 :Bool;
  # True when `qualityOffers` answers which audio quality an account would
  # download for a title. The host's quality-upgrade check asks only stores
  # that declare it.
  qualityOffers @4 :Bool;
  # True when `listSeries` answers the books of a series by the store's own
  # series id. The host fills series from this store's ids only when set.
  seriesListing @5 :Bool;
  # True when `listContributor` answers the books of a contributor by the
  # store's own contributor id. The host fills people from this store's ids
  # only when set.
  contributorListing @6 :Bool;
  # True when `expandCandidates`, sent a seed that names only one of this
  # store's own product ids (its `source` and `productId`, with no title,
  # people or series), answers that product's related list as the store
  # shows it ("listeners also enjoyed", "you might also like") and nothing
  # else. The host's catalog fill asks only stores that declare it for the
  # related lists of the books the library holds or wishes for.
  relatedListing @7 :Bool;
  # True when `listFeeds` and `readFeed` answer: the store offers ranked
  # lists of books (bestsellers, deals, editors' picks) that the host shows
  # as Discover shelves. The host asks only stores that declare it.
  feeds @8 :Bool;
  # The parts of a patron's own state on this store (listening position,
  # finished flag, ratings, review) that `readPersonalState` answers. All
  # false (the default) means the host never asks.
  personalReads @9 :PersonalFields;
  # The parts of a patron's own state `writePersonalState` saves on the
  # store. All false (the default) means the host never sends changes.
  personalWrites @10 :PersonalFields;
  # How the host names the titles it asks about: by the product ids the
  # account's scan listed (the default), or, for a store that keeps a
  # patron's shelves without selling them, by the identifiers of the
  # patron's titles in the library (`ReadPersonalStateParams.titles`).
  personalMatch @11 :PersonalMatch;
  # The scale the store rates on. The host keeps a patron's own rating in
  # half stars and converts at the boundary
  # (`docs/adr/store-personal-state.md`). The default is whole stars.
  ratingScale @12 :RatingScale;
  # True when `listWantedTitles` answers: the store keeps a list of titles
  # the account holder wants to read. The host asks only stores that
  # declare it. When the store is matched by product id and also reads and
  # writes `readingStatus`, that status says only whether a title is on the
  # list: the host asks for it by `ReadPersonalStateParams.titles` to send
  # the patron's wishes, and not for the titles the account holds.
  wantedTitles @13 :Bool;
  # True when every title the store lists is free to download and needs no
  # sign-in (public-domain recordings, a publisher's giveaways): the host
  # calls `fetchTitle` for it with empty `credentials`. The host lets a
  # patron add such a title to the library straight from its catalog record
  # (`catalogDetail`, so `detailByProductId` must be true too), and keeps it
  # under an account of its own making that holds no sign-in. Only valid with
  # `portalAuthMode = none`; the store then counts as one that sells, so its
  # titles are listed, priced (`priceCents = 0`) and shown on its feeds'
  # shelves like any store's.
  openTitles @14 :Bool;
  # True when `fetchTitle` answers `FetchOptions.recordsOnly`: the store's
  # own records of a title (`catalogRecord`, `annotations`) without its
  # audio. The host then takes the audio from a copy it can reach and asks
  # the store only for the records. A store that leaves it false is never
  # sent `recordsOnly`.
  storeRecords @15 :Bool;
  # True when `listEpisodes` answers: the store lists the episodes of a show
  # by the show's product id, newest first, and says when to look again. The
  # host asks only stores that declare it, for the shows a patron follows.
  # It holds the episodes as free titles, so it honours this only for a
  # store with no sign-in (`portalAuthMode = none`).
  episodeListing @16 :Bool;
  # True when the store finds a show by an address a patron gives (a podcast
  # feed) rather than in a catalog of its own. The host then keeps each
  # show's address sealed and sends it with every `listEpisodes` and
  # `fetchTitle` call for the show. Only valid with `episodeListing`.
  showAddresses @17 :Bool;
}

# How `readPersonalState` and `writePersonalState` name titles.
enum PersonalMatch {
  # By the store product ids the account's scan listed.
  products @0;
  # By the identifiers of the patron's titles in the library: the store
  # holds no products for the account (a reading tracker such as
  # Hardcover) and finds each title by ISBN, ASIN or its own id.
  identifiers @1;
}

# What kind of scale a store rates titles on.
enum RatingScaleKind {
  # Whole stars: `PersonalStateEntry.ratingSteps` 1 to 5, or the three
  # whole-star ratings when `RatingScale.dimensions` is set.
  wholeStars @0;
  # Half stars: `PersonalStateEntry.ratingSteps` 1 to 10 is 0.5 to 5 stars.
  halfStars @1;
  # Points: `ratingSteps` 1 to `RatingScale.steps` (2 to 100).
  points @2;
  # Thumbs: `ratingSteps` 1 is a thumb down and `RatingScale.steps` (2 or
  # 3) a thumb up; 2 of 3 is neutral.
  thumbs @3;
}

# The scale a store rates titles on.
struct RatingScale {
  # The kind of scale.
  kind @0 :RatingScaleKind;
  # The scale's top step for `points` (2 to 100) and `thumbs` (2 or 3);
  # ignored for stars.
  steps @1 :UInt32;
  # True when the store rates the performance and the story apart from
  # the overall rating (`PersonalStateEntry.ratingPerformance` and
  # `ratingStory`, whole stars; Audible). Only a `wholeStars` scale may
  # declare it. False (the default) means the store keeps one overall
  # rating, and the host keeps Bookclerk's performance and story ratings
  # whatever the store answers.
  dimensions @2 :Bool;
}

# Where the account holder is with a title on a store that tracks reading.
enum ReadingStatus {
  # The store did not say, or the field was not asked for.
  unknown @0;
  # The title is on no shelf (never shelved, or taken off).
  none @1;
  # Wants to read it.
  wantToRead @2;
  # Reading or listening now.
  reading @3;
  # Read it.
  read @4;
  # Stopped without finishing.
  didNotFinish @5;
}

# One title the host asks a store about by its identifiers
# (`PersonalMatch.identifiers`, or a wish on a store with
# `CatalogCapabilities.wantedTitles`).
struct PersonalTitleRef {
  # The host's key for the title (its work id); entries answer with it as
  # `PersonalStateEntry.productId`.
  productId @0 :Text;
  # The title's identifiers in the library (ISBN, ASIN, the store's own
  # schemes); at most `maxPersonalTitleIdentifiers`.
  identifiers @1 :List(Identifier);
  # The store's own reference for the title, as an earlier entry's
  # `storeRef` gave it; empty before the store first matched it.
  storeRef @2 :Text;
}

# Portal Accounts connect mode for storefronts.
enum PortalAuthMode {
  # Guest did not declare a mode; the host assumes password login.
  unspecified @0;
  # Email / password login through the Accounts UI.
  password @1;
  # Browser sign-in through `loginStart`, `loginRequest` and
  # `loginComplete`, served on the library's own origin (`SignInOffer`).
  oauth @2;
  # No sign-in at all: a catalog-only storefront, such as one that only
  # serves feeds. The Accounts page offers it no card and the portal
  # sign-in routes refuse it. An account stored before the plugin turned
  # to `none` is still revoked when it is removed.
  none @3;
}

# Portal brand crossing the RPC boundary. Distinct from `plugin.toml`
# `logo`: `iconUrl` is the live URL or data URI the SPA renders.
struct Brand {
  # Brand id (often matches the plugin id); empty means "no brand".
  id @0 :Text;
  # Display name shown next to the brand swatch.
  name @1 :Text;
  # Background CSS color (hex or named).
  bg @2 :Text;
  # Foreground CSS color for text on `bg`.
  fg @3 :Text;
  # Accent CSS color for highlights / CTAs.
  accent @4 :Text;
  # Icon URL or data URI for the portal.
  iconUrl @5 :Text $optional;
}

# One discoverable config option group advertised for sources.
struct ConfigOption {
  # Config key under the plugin's `config.toml` table.
  key @0 :Text;
  # Operator-facing label for the option group.
  label @1 :Text;
  # Allowed selectable values for this key.
  values @2 :List(ConfigOptionValue);
}

# One selectable value under a `ConfigOption`.
struct ConfigOptionValue {
  # Value written to config when selected.
  id @0 :Text;
  # Operator-facing label for this value.
  label @1 :Text;
}

# Declared plugin CLI surface (`PluginCli.describe` / `describe().cli`).
struct CliSchema {
  # Commands exposed as `bookclerk plugins <id> <command> ...`.
  commands @0 :List(CliCommandSpec);
}

# One plugin CLI command under `CliSchema`.
struct CliCommandSpec {
  # Command verb after the plugin id (for example "ping").
  name @0 :Text;
  # Short help text for `--help`.
  about @1 :Text $optional;
  # Argument / flag specs for this command.
  args @2 :List(CliArgSpec);
}

# Value kind for a `CliArgSpec`.
enum CliArgKind {
  # Free-form string argument (default).
  string @0;
  # Boolean flag ("true" / "false").
  bool @1;
  # Integer argument.
  int @2;
  # Filesystem path argument.
  path @3;
}

# One CLI argument or flag under a `CliCommandSpec`.
struct CliArgSpec {
  # Internal arg name used as `CliArg.name` on invoke.
  name @0 :Text;
  # Long flag without leading dashes (e.g. "message" -> `--message`).
  long @1 :Text $optional;
  # Short flag character (e.g. "m" -> `-m`).
  short @2 :Text $optional;
  # Parsed value kind.
  kind @3 :CliArgKind;
  # When true, the host rejects invoke if the arg is missing.
  required @4 :Bool;
  # Default string form when the operator omits the arg.
  default @5 :Text $optional;
  # Help text for this arg.
  about @6 :Text $optional;
  # When true, the arg is positional rather than a flagged option.
  positional @7 :Bool;
}

# One named argument value passed to `PluginCli.invoke`.
struct CliArg {
  # Arg name matching a `CliArgSpec.name`.
  name @0 :Text;
  # String form of the value (the guest parses per `CliArgSpec.kind`).
  value @1 :Text;
}

# Params of `PluginCli.invoke`.
struct CliInvokeParams {
  # Command name matching a `CliCommandSpec.name`.
  command @0 :Text;
  # Named argument values.
  args @1 :List(CliArg);
}

# Result of `PluginCli.invoke`.
struct CliInvokeResult {
  # Process-style exit code (0 = success).
  exitCode @0 :Int32;
  # Captured standard output text.
  stdout @1 :Text;
  # Captured standard error text.
  stderr @2 :Text;
  # Structured payload for machine consumers; empty `mediaType` when absent.
  payload @3 :ExtensibleConfig;
}

# Result union of `PluginCli.describe`.
struct CliSchemaReply {
  union {
    # Success: declared CLI surface.
    ok @0 :CliSchema;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `PluginCli.invoke`.
struct CliInvokeReply {
  union {
    # Success: command output.
    ok @0 :CliInvokeResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Author-facing database adapter configuration carried in
# `DatabaseContext.adapter`. This is the generic bootstrap mechanism for
# third-party adapters: the operator's granted `[database.<id>]` table plus
# the scoped writable data dir. First-party host-managed adapters receive
# host-private connect params in `DatabaseContext.config` instead.
struct DatabaseAdapterConfig {
  # Scoped writable directory for this plugin (`.../plugins/<id>/data`).
  pluginDataDir @0 :Text;
  # Granted plugin settings (operator `[database.<id>]` table) as
  # `application/json`; `{}` when the operator configured nothing.
  settings @1 :ExtensibleConfig;
  # Named plugin database binding this open serves; empty for the primary
  # library open. Adapters advertising `DbCapabilities.pluginDatabases` must
  # serve each binding from its own isolated database.
  binding @2 :Text $optional;
  # Host-issued opaque instance id for this (owner plugin, binding) pair.
  # Collision-resistant and stable across re-opens. Empty for the primary
  # library open. Third-party adapters must key isolated databases on this
  # value rather than `binding` alone (two plugins may both declare `DB`).
  instanceId @3 :Text $optional;
  # When true, open an existing binding unit and do not provision a missing
  # one (read-only backup capture). False lets the adapter create the unit.
  openExisting @4 :Bool;
}

# Operator-facing diagnostic lines printed by `bookclerk plugins diagnose`.
struct DiagnoseResult {
  # Human-readable probe lines.
  lines @0 :List(Text);
}

# Result union of `diagnose`.
struct DiagnoseReply {
  union {
    # Success: diagnostic lines.
    ok @0 :DiagnoseResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Source account metadata returned from login and stored by the host.
struct SourceAccount {
  # Stable account id within this source plugin.
  accountId @0 :Text;
  # Source plugin id (the host forces this to the guest's install id).
  source @1 :Text;
  # Storefront marketplace / region code (for example `us`, `uk`).
  marketplace @2 :Text;
  # Operator-facing label.
  label @3 :Text $optional;
  # When true, bare / scheduled scans include this account. Explicit CLI
  # `--account` bypasses this flag.
  scanEnabled @4 :Bool;
}

# Params of `ContentSource.login` and `ContentSource.loginStart`. Password
# sources fill email/password; OAuth sources use callback / external fields.
# There is no files-dir root or library DB path -- only `pluginDataDir`.
struct LoginParams {
  # Scoped writable directory for this plugin only (`.../plugins/<id>/data`).
  pluginDataDir @0 :Text;
  # Marketplace / locale for the storefront; empty means the guest default.
  marketplace @1 :Text;
  # Operator label stored on the account row.
  label @2 :Text $optional;
  # Account email / username for password logins; empty for pure OAuth.
  email @3 :Text $optional;
  # Account password for password logins; never logged; empty for OAuth.
  password @4 :Text $optional;
  # When true, overwrite an existing sealed credential for this account.
  force @5 :Bool;
  # Unused: hosts leave it empty since browser sign-in moved to `signIn`,
  # and guests ignore it. Kept so the ordinals stay append-only.
  callbackBind @6 :Text $optional;
  # Unused: hosts leave it empty since browser sign-in moved to `signIn`,
  # and guests ignore it. Kept so the ordinals stay append-only.
  callbackIpc @7 :Text $optional;
  # Unused: hosts leave it empty since browser sign-in moved to `signIn`,
  # and guests ignore it. Kept so the ordinals stay append-only.
  callbackPublicBase @8 :Text $optional;
  # When true, the operator pastes the store's redirect URL back instead of
  # the host serving the sign-in.
  external @9 :Bool;
  # Pre-supplied OAuth redirect URL (paste flow).
  responseUrl @10 :Text $optional;
  # Prefer QR output when the guest supports it.
  showQr @11 :Bool;
  # Seconds a browser sign-in may take to complete; guest default when 0.
  timeoutSecs @12 :UInt64 $optional;
  # Store-specific knobs as `application/json`; guests may ignore unknowns.
  extra @13 :ExtensibleConfig;
  # Where the host serves this browser sign-in, on `loginStart` only. Its
  # `path` is empty on `login`, and on a `loginStart` from a host that
  # cannot serve one: the guest then fails with `unsupported` or falls back
  # to `external`.
  signIn @14 :SignInOffer;
}

# The host's offer for one browser sign-in (`LoginParams.signIn`).
#
# The host serves `path` on the library's own origin, the one the person's
# browser already reaches it at (a domain name, a local address, a branch,
# the hosted demo), and forwards every request under it to the guest's
# `ContentSource.loginRequest`. The guest needs no listener of its own. It
# answers `loginStart` with a URL under `path` to serve its own pages (a
# sign-in proxy), or with the provider's page when the provider redirects
# back to `origin` + `path`.
struct SignInOffer {
  # Path prefix on the library's origin, such as
  # `/api/portal/sign-in/3f9c...`: starts with `/`, no trailing slash, at
  # most `maxSignInPathBytes`. Its last segment is a host-chosen token of
  # 128 random bits, the only thing that admits a request, so the guest
  # must not show it to anyone but the person signing in.
  path @0 :Text;
  # The library's public origin (`https://books.example.com`), no path or
  # trailing slash, when the operator pinned one; empty otherwise. A guest
  # whose provider needs an absolute redirect URL refuses with
  # `unsupported` when it is empty.
  origin @1 :Text $optional;
}

# One browser request under `SignInOffer.path`, for
# `ContentSource.loginRequest`.
struct SignInRequest {
  # Session id `loginStart` returned.
  sessionId @0 :Text;
  # Request method, an HTTP token (`GET`, `POST`, ...).
  method @1 :Text;
  # Path and query in origin form, starting with `SignInOffer.path`, at
  # most `maxSignInTargetBytes`.
  target @2 :Text;
  # Request header fields in order, at most `maxSignInHeaders` and
  # `maxSignInHeaderBytes`. The host removes `cookie`, `authorization`,
  # `host`, hop-by-hop and forwarding fields: the library's own sign-in
  # never reaches the guest.
  headers @3 :List(OriginHeader);
  # Request body, at most `maxSignInRequestBodyBytes`; empty when none.
  body @4 :Data;
}

# The guest's answer to one `SignInRequest`.
struct SignInResponse {
  # HTTP status code, 200 to 599 and never `101`.
  status @0 :UInt16;
  # Response header fields, at most `maxSignInHeaders` and
  # `maxSignInHeaderBytes`. The host keeps only `content-type`, `location`
  # (a path under `SignInOffer.path`, or an absolute `https://` URL) and
  # `cache-control`, and sets its own security headers: the page runs in a
  # sandbox with no access to the library's origin, and sets no cookies.
  headers @1 :List(OriginHeader);
  # Response body, at most `maxSignInResponseBodyBytes`.
  body @2 :Data;
  # True when this answer ends the browser's part: the guest holds what
  # `loginComplete` needs. The host then serves its own finish page in place
  # of `headers` and `body`, so a person who came from a Bookclerk app finds
  # the way back to it. A guest still sends its "you can close this tab"
  # page, for hosts that do not know this field.
  finished @3 :Bool;
  # A form for the host to show in place of `headers` and `body`: empty, or
  # one entry. Password managers refuse to fill a sandboxed page,
  # so a guest that asks for a store's user name and password itself
  # describes the form here and the library writes the page, outside the
  # sandbox. A guest still sends the form as a page in `body`, for hosts
  # that do not know this field. An answer whose form breaks a rule below is
  # refused with `502`.
  form @4 :List(SignInForm);
}

# A sign-in form the host writes for the guest (`SignInResponse.form`).
# Every text is plain text of at most `maxSignInFormTextBytes`, never HTML.
struct SignInForm {
  # Where the form posts, as `application/x-www-form-urlencoded`: a path
  # under `SignInOffer.path`.
  action @0 :Text;
  # What the form asks for, shown above the fields.
  note @1 :Text $optional;
  # What went wrong, shown first and announced to screen readers: the
  # store's own error, for example.
  error @2 :Text $optional;
  # The fields in order, 1 to `maxSignInFormFields`, each with its own name.
  fields @3 :List(SignInField);
  # Label of the button that sends the form.
  submitLabel @4 :Text;
  # Label of a second button that sends the form without checking that its
  # fields are filled in, to sign in another way. It adds `other=1`.
  otherLabel @5 :Text $optional;
}

# One field of a `SignInForm`.
struct SignInField {
  # Form field name: ASCII letters, digits and `_`, and not `other`.
  name @0 :Text;
  # Visible label.
  label @1 :Text;
  # What the field holds.
  kind @2 :SignInFieldKind;
  # What the field starts with, or the chosen option's `value`. Must be
  # empty for `password`.
  value @3 :Text $optional;
  # The choices of a `choice` field, 1 to `maxSignInFieldOptions`; empty for
  # every other kind.
  options @4 :List(SignInFieldOption);
}

# What a `SignInField` holds.
enum SignInFieldKind {
  # The account's user name or email address, which password managers fill.
  username @0;
  # The account's password, which password managers fill.
  password @1;
  # One of the field's `options`.
  choice @2;
  # A value the person does not see.
  hidden @3;
}

# One choice of a `SignInField`.
struct SignInFieldOption {
  # The value the form sends.
  value @0 :Text;
  # What the person reads.
  label @1 :Text;
}

# Result union of `ContentSource.loginRequest`.
struct SignInResponseReply {
  union {
    # Success: the answer to serve (any HTTP status).
    ok @0 :SignInResponse;
    # Typed failure; the host answers `502`. `code` is a `PluginErrorCode`
    # wire string.
    err @1 :PluginError;
  }
}

# Result of `ContentSource.login` / `loginComplete`: account metadata plus
# opaque credentials for the host to seal into `encrypted_secrets`
# (`provider = plugin id`). Guests never write secrets into the library DB.
struct LoginResult {
  # Account row fields for the host to upsert.
  account @0 :SourceAccount;
  # Opaque credential blob the host seals; empty when login only refreshed
  # metadata. Guests choose the encoding (typically JSON bytes).
  credentials @1 :Data $optional;
}

# Result of `ContentSource.loginStart` (interactive OAuth). The person
# opens `url`; the host forwards each request under `LoginParams.signIn.path`
# to `loginRequest` with `sessionId`, and `loginComplete` later uses it too.
struct LoginStartResult {
  # Opaque session id for `loginRequest` and `loginComplete`.
  sessionId @0 :Text;
  # Browser URL the person should open: a path under
  # `LoginParams.signIn.path` (the host serves it on the library's origin),
  # or an absolute `https://` URL of the provider's own page.
  url @1 :Text;
}

# Params of `ContentSource.loginComplete`.
struct LoginCompleteParams {
  # Session id previously returned by `loginStart`.
  sessionId @0 :Text;
}

# Result union of `ContentSource.login` / `loginComplete`.
struct LoginReply {
  union {
    # Success: account plus credentials to seal.
    ok @0 :LoginResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `ContentSource.loginStart`.
struct LoginStartReply {
  union {
    # Success: session id and browser URL.
    ok @0 :LoginStartResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Host-sealed credentials for one account, delivered on `scan`.
struct AccountCredential {
  # Account id the blob belongs to.
  accountId @0 :Text;
  # Opaque credential bytes exactly as the guest returned them at login.
  credentials @1 :Data;
  # True when another install keeps this account's sign-in (a branch keeps a
  # `credentials = "single_keeper"` account for this library): use the
  # access token as it is and never refresh it at the store. When it has
  # expired, fail with `unauthorized` and `details.reason =
  # "refresh_kept_elsewhere"`; the host then asks the keeper to refresh.
  refreshKeptElsewhere @2 :Bool;
}

# Params of `ContentSource.scan`: one page of one account's scan pass. The
# host injects that account's sealed credentials so the plugin does not need a
# private credential store under `pluginDataDir`, and drives the pass page by
# page: the first call of a pass sends an empty `cursor`, every later call
# echoes the previous page's `nextCursor`.
struct ScanParams {
  # Scoped plugin data directory.
  pluginDataDir @0 :Text;
  # Account this pass scans; always one of the plugin's connected accounts.
  accountId @1 :Text;
  # Storefront page size; the host always sends an explicit value.
  pageSize @2 :UInt32;
  # When true, import podcast/episode-style rows.
  importEpisodes @3 :Bool;
  # When true, import Plus/catalog entitlement titles.
  importPlusTitles @4 :Bool;
  # Host-loaded credential blob for `accountId`.
  credential @5 :AccountCredential;
  # Opaque position the guest returned as `ScanPage.nextCursor`; empty on the
  # first page of a pass. At most `maxScanCursorBytes`.
  cursor @6 :Text;
  # Opaque token the guest returned as `ScanPage.syncToken` at the end of the
  # account's last pass; empty asks for a full pass. At most
  # `maxScanCursorBytes`.
  syncToken @7 :Text;
}

# What family of creative work a record describes (FRBR work). Every record
# names one: `unspecified` is refused by the host, so a guest that forgets
# the field fails instead of silently describing a book. Whether a podcast
# work is a show or an episode is structural, not a kind: an episode names
# its show through `parentProductId`, a show names no parent.
enum WorkKind {
  # Not set; the host refuses the record.
  unspecified @0;
  # A book: fiction or non-fiction, in any expression (read, narrated,
  # dramatised, illustrated) and on any carrier.
  book @1;
  # A podcast: the show, or one episode of it when the record names a
  # parent.
  podcast @2;
}

# How a work is realised (FRBR expression): the kind of content you get,
# independent of the carrier. A translation is not a kind: the expression's
# language and its translator credits say it. `unspecified` is refused.
enum ExpressionKind {
  # Not set; the host refuses the record.
  unspecified @0;
  # The written text, as sold in print and ebook editions.
  text @1;
  # A reading of the text by one or more narrators.
  narration @2;
  # A full-cast dramatisation or performance of the work.
  dramatisation @3;
  # Sequential art: comics, graphic novels, manga.
  graphic @4;
  # Audio that is itself the first realisation rather than a reading of a
  # text: podcast episodes, lectures, single-voice originals.
  originalAudio @5;
}

# Carrier of an edition (FRBR manifestation): what form you receive.
# Whether the host acquires an edition depends on the storefront's
# `MediaSupport.fetches` and what the host supports, not on this value
# alone. `unspecified` is refused.
enum MediaKind {
  # Not set; the host refuses the record.
  unspecified @0;
  # Downloadable audio: audiobooks and podcast episodes.
  audio @1;
  # A downloadable document: EPUB, PDF, CBZ and similar.
  ebook @2;
  # A printed edition.
  print @3;
}

# Media a plugin works with, declared in `describe()` and in the manifest's
# `[media]` table. Required for plugins that export the storefront or
# metadata entrypoint: the host refuses to spawn one whose `workKinds` or
# `lists` is empty, holds `unspecified`, or is wider than its manifest, and
# refuses any record whose kinds fall outside the declaration.
struct MediaSupport {
  # Work kinds the plugin reports.
  workKinds @0 :List(WorkKind);
  # Edition carriers the plugin reports in scans, catalog search and
  # metadata records.
  lists @1 :List(MediaKind);
  # Edition carriers `ContentSource.fetchTitle` can deliver; a subset of
  # `lists`. Empty for metadata providers and for stores that only list.
  fetches @2 :List(MediaKind);
}

# Scheme of an external identifier. The scheme fixes whether the id names a
# work or an edition, and whether it is strong (unique) or weak (shared).
enum IdentifierScheme {
  # ISBN-10 or ISBN-13 of an edition; weak, because one ISBN can sit on
  # several editions. The host normalises it to ISBN-13.
  isbn @0;
  # Amazon ASIN of an edition in one marketplace; strong.
  asin @1;
  # OpenLibrary edition id (`OL…M`); strong.
  openLibraryEdition @2;
  # OpenLibrary work id (`OL…W`); names the work, not an edition.
  openLibraryWork @3;
  # Hardcover book id (decimal); names the work, not an edition.
  hardcoverBook @4;
  # Hardcover edition id (decimal); strong.
  hardcoverEdition @5;
  # Global catalog id of an edition (`E` and 26 Crockford base32
  # characters); strong.
  catalogEdition @6;
  # Global catalog id of a work (`W` and 26 Crockford base32 characters);
  # names the work, not an edition.
  catalogWork @7;
  # Any other source's id of an edition, as `label:value`
  # (`librivox:47`); strong. The label is one the plugin declares under
  # `[source_ids]`, so a new source needs no scheme of its own.
  sourceEdition @8;
  # Any other source's id of a work, as `label:value`; names the work, not
  # an edition.
  sourceWork @9;
}

# One external identifier a storefront or metadata provider reports.
struct Identifier {
  # Scheme the value belongs to; it decides the identifier's level.
  scheme @0 :IdentifierScheme;
  # The identifier as the source printed it; the host trims and normalises.
  value @1 :Text;
  # Marketplace the id is scoped to (ASIN); absent for global schemes.
  marketplace @2 :Text $optional;
}

# A contributor's responsibility for a work, expression or edition.
enum CreditRole {
  # Wrote the work.
  author @0;
  # Reads the text in a narration.
  narrator @1;
  # Translated the text.
  translator @2;
  # Edited the work or the edition.
  editor @3;
  # Illustrated the work or the edition.
  illustrator @4;
  # Published the edition.
  publisher @5;
  # Hosts a podcast show or episode.
  host @6;
  # Performs a part in a dramatisation.
  cast @7;
  # Adapted the work into a dramatisation.
  adaptor @8;
}

# Which level a credit attaches to. Ordinal 0 is the role's usual level, so
# a guest sets this only when a credit departs from it.
enum CreditLevel {
  # The role's usual level: author and adaptor on the work; narrator,
  # translator, host and cast on the expression; editor, illustrator and
  # publisher on the edition.
  roleDefault @0;
  # The work.
  work @1;
  # The expression.
  expression @2;
  # The edition.
  edition @3;
}

# One credited contributor. Credits are listed in billing order.
struct Credit {
  # Contributor display name as the source prints it, one person or body.
  name @0 :Text;
  # What the contributor did.
  role @1 :CreditRole;
  # Level the credit attaches to.
  level @2 :CreditLevel;
  # The store's own id for this contributor (an Audible author ASIN) when
  # it has one. Two credits with one store id are one person to the host;
  # a name alone never joins two people (docs/adr/entity-identity.md).
  storeContributorId @3 :Text $optional;
}

# One piece of a genre label path, as the source names it.
struct GenreLabelPiece {
  # The piece's display text as the source prints it ("Epic", "Fantasy",
  # "FIC009000"). Never translated or mapped by the plugin.
  name @0 :Text;
  # The source's own id for this node when it has one (an Audible category
  # id, a Thema or BISAC code an ONIX feed carried).
  sourceId @1 :Text $optional;
}

# One genre label as the source gives it. A store with a category tree sends
# the whole ladder, broadest first ("Science Fiction & Fantasy" > "Fantasy" >
# "Epic"); a flat tag is a one-piece path. Plugins split combined strings
# into labels but never map them: the host matches every label to the
# library's genre vocabulary (docs/adr/genre-vocabulary.md).
struct GenreLabel {
  # The path's pieces, broadest first; never empty.
  path @0 :List(GenreLabelPiece);
}

# A work's place in one series.
struct SeriesEntry {
  # Series name as the source prints it.
  name @0 :Text;
  # Position label as the source prints it (`1`, `2.5`, `1-3`).
  position @1 :Text $optional;
  # The store's own id for the series (an Audible series ASIN) when known.
  storeSeriesId @2 :Text $optional;
}

# One library title returned by `ContentSource.scan`. The host forces `source`
# to the plugin id and, until the library stores works, expressions and
# editions, maps the record onto one flat library row.
struct ScanBook {
  # Account that owns this library entry.
  accountId @0 :Text;
  # Storefront product / SKU id.
  productId @1 :Text;
  # Primary title string.
  title @2 :Text;
  # Marketplace / region when known.
  marketplace @3 :Text $optional;
  # Publisher name when known.
  publisher @4 :Text $optional;
  # Runtime in whole minutes when known.
  lengthMinutes @5 :Int64 $optional;
  # Subtitle when distinct from `title`.
  subtitle @6 :Text $optional;
  # Kind of work the title is.
  workKind @7 :WorkKind;
  # How the work is realised in this edition.
  expressionKind @8 :ExpressionKind;
  # Carrier of this edition.
  mediaKind @9 :MediaKind;
  # External identifiers (ISBN, ASIN, OpenLibrary ids).
  identifiers @10 :List(Identifier);
  # Credited contributors in billing order.
  credits @11 :List(Credit);
  # Series the work belongs to.
  seriesEntries @12 :List(SeriesEntry);
  # Product id of the parent podcast show, for a podcast episode.
  parentProductId @13 :Text $optional;
  # Content language code when known.
  language @14 :Text $optional;
  # Whether the edition is abridged when the storefront says so.
  abridgement @15 :Abridgement;
  # Publication date as RFC 3339 when known.
  publishedAt @16 :Text $optional;
  # When the account bought or added the title, as RFC 3339, when known.
  purchasedAt @17 :Text $optional;
  # Genre labels as the source gives them, ladders whole.
  genres @18 :List(GenreLabel);
  # Whether the storefront marks the edition explicit (adult) content.
  explicitness @19 :Explicitness;
  # The store's synopsis of the title (its publisher summary), as the store
  # gives it (it may hold simple HTML), when known. The host keeps it on the
  # listing and fills the work's description with it when the work has none.
  description @20 :Text $optional;
  # On what terms the account holds the title.
  entitlement @21 :ScanEntitlement;
  # Whether the account can download or play the title now. A store that
  # keeps a title listed after its terms end (a membership title that left
  # the catalog) reports `ended`: the host keeps the title in the library
  # and acquires it only while access is `available` or unspecified.
  access @22 :HoldingAccess;
  # The store's cover image of the title, an absolute `https` URL, when
  # known. The host keeps it on the listing and downloads it through a media
  # downloader only when a page shows it; a client never sees the URL. Send
  # an address that stays the same between scans: one that changes every
  # time makes the title read as changed on every delta scan.
  coverUrl @23 :Text $optional;
}

# On what terms an account holds a scanned title (`ScanBook.entitlement`).
enum ScanEntitlement {
  # The storefront did not say; the host records a purchase.
  unspecified @0;
  # Bought outright: the account keeps it.
  purchase @1;
  # Included with a store membership while the title stays in the catalog
  # and the membership lasts.
  membership @2;
  # Borrowed for a time.
  loan @3;
  # Given away by the store.
  free @4;
}

# Whether an account can download or play a scanned title now
# (`ScanBook.access`).
enum HoldingAccess {
  # The storefront did not say; the host treats the title as available.
  unspecified @0;
  # The account can download and play the title now.
  available @1;
  # The title stays in the account's library, but the store does not let
  # the account download or play it now.
  ended @2;
}

# One page of an account's scan pass, the result of `ContentSource.scan`.
# A pass is the run of pages from an empty `cursor` to the page whose
# `nextCursor` is empty; `syncToken` and `complete` are read from that last
# page only. A guest that does not page answers the first call with every
# title, an empty `nextCursor` and `complete = true`.
struct ScanPage {
  # Titles for the host to upsert; at most `maxScanPageBooks`.
  books @0 :List(ScanBook);
  # Product ids the storefront reports as gone from the account since the
  # pass's `syncToken` (delta passes only); at most `maxScanPageBooks`.
  removed @1 :List(Text);
  # Opaque position of the next page; empty ends the pass. At most
  # `maxScanCursorBytes`; never equal to the cursor this page answered.
  nextCursor @2 :Text;
  # On the last page: the opaque token the host sends as
  # `ScanParams.syncToken` on the account's next pass; empty means the next
  # pass is a full one. At most `maxScanCursorBytes`.
  syncToken @3 :Text;
  # On the last page: true when the pass listed every title the account
  # holds (a full pass), false for a delta pass that listed only changes.
  complete @4 :Bool;
  # Storefront requests this page took.
  storePages @5 :UInt32;
  # The account's credentials as the guest holds them after refreshing them
  # while producing this page (for example a renewed access token): the
  # same encoding login returned, a JSON object of at most
  # `maxRefreshedCredentialBytes`. The host stores them in place of the
  # credentials it sent, unless the account was signed in again meanwhile,
  # and sends them on the pass's later pages. Empty when nothing changed.
  refreshedCredentials @6 :Data $optional;
}

# Result union of `ContentSource.scan`.
struct ScanReply {
  union {
    # Success: one page of the pass.
    ok @0 :ScanPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Fetch-relevant acquire knobs the host forwards so external load matches
# in-process. Packaging / naming knobs stay host-side.
struct FetchOptions {
  # Prefer Widevine/CENC download when the store offers it.
  widevine @0 :Bool;
  # Prefer xHE-AAC on the Widevine path when offered.
  xheAac @1 :Bool;
  # Retired: hosts never send it and guests ignore it. A guest cannot read a
  # path its jail does not hold; a plugin that takes a device file of the
  # operator's declares a `secret` setting.
  widevineCdmPath @2 :Text $optional;
  # The outside service that may hand out a Widevine device file for this
  # account: `default` for the one the plugin knows, or the service's URL.
  # Sent only once the account's owner allowed that service. Empty means they
  # have not: send nothing to any service, and when the download needs a file
  # fail with `forbidden` and `details.reason = "cdm_service_not_allowed"`;
  # the host then asks the owner. `off` means the operator turned it off.
  widevineCdmProvider @3 :Text $optional;
  # When true, download a cover image alongside audio.
  downloadCover @4 :Bool;
  # When true, hand back the title's companion PDF as a `companionPdf` file
  # when the store has one.
  downloadPdf @5 :Bool;
  # Cover image size request (`500`, `1215`, or `native`).
  coverSize @6 :Text;
  # Preferred chapter API layout when fetching (`tree` or `flat`).
  chapterLayout @7 :Text;
  # When true, trim Audible brand intro/outro from the remux window.
  stripAudibleBrandAudio @8 :Bool;
  # When true, hand back the account's clips and bookmarks for the title as
  # an `annotations` file when the store keeps them.
  downloadClipsBookmarks @9 :Bool;
  # Retired: hosts always send false and guests ignore it. A kept encrypted
  # download plays only with its keys, which the host does not store.
  retainAaxFile @10 :Bool;
  # Fetch speed cap in KB/s (`0` = unlimited).
  downloadSpeedLimitKbps @11 :UInt32;
  # When true, hand back the store's catalog record of the title as a
  # `catalogRecord` file.
  saveMetadataJson @12 :Bool;
  # When true, hand back only the records `saveMetadataJson` and
  # `downloadClipsBookmarks` ask for, and download no audio, cover or PDF:
  # `PlainFetch.files` then holds at most one `catalogRecord` and one
  # `annotations` file, or none when the store has neither, and
  # `mediaKind`, the chapters and the cuts are ignored. A reply with any
  # other file is refused. Answer with an error when the store did not
  # answer, so the host can tell that from a title without records. Sent
  # only to a storefront that declares `CatalogCapabilities.storeRecords`.
  recordsOnly @13 :Bool;
}

# Params of `ContentSource.fetchTitle`. The plugin answers with plain
# (DRM-free) streams, which the host drains into its own work folder. The
# host injects credentials; guests must not open `library.db` or
# `master.key`.
struct FetchTitleParams {
  # Scoped plugin data directory.
  pluginDataDir @0 :Text;
  # Account whose credentials apply.
  accountId @1 :Text;
  # Library / storefront title id to download.
  titleId @2 :Text;
  # Host-loaded credential blob for this account; empty when unavailable.
  credentials @3 :Data $optional;
  # Granted `[sources.<id>]` table as `application/json`.
  sourceConfig @4 :ExtensibleConfig;
  # Fetch-relevant acquire options.
  fetch @5 :FetchOptions;
  # As `AccountCredential.refreshKeptElsewhere`, for `credentials`.
  refreshKeptElsewhere @6 :Bool;
  # Bytes the host already holds from an earlier attempt at this title, per
  # file key. Empty on a fresh start. The guest may begin those files'
  # bodies at the given offsets (`FetchedStream.startOffset`).
  resume @7 :List(FetchResume);
  # For an episode of a show the host follows by its address
  # (`CatalogCapabilities.showAddresses`): that address, kept like a
  # password, since a member's feed carries its key in it. Empty otherwise.
  showAddress @8 :Text $optional;
  # For an episode of a show the host follows: the show's product id. Empty
  # otherwise.
  showId @9 :Text $optional;
}

# How far an earlier attempt got with one file (`FetchTitleParams.resume`).
struct FetchResume {
  # The file's `FetchedStream.key` from the earlier attempt.
  key @0 :Text;
  # Bytes of the file the host holds, from the start of the file.
  offset @1 :UInt64;
  # The earlier attempt's `FetchedStream.validator`, echoed; empty when it
  # had none. A guest whose current validator differs restarts the file.
  validator @2 :Text $optional;
}

# What one fetched file is to the edition it belongs to.
enum FetchedFileRole {
  # Not set; the host refuses a file without a role.
  unspecified @0;
  # One ordered piece of the edition (an audio part or chapter file, one
  # volume of a set). The host joins parts in list order.
  part @1;
  # The whole edition in one file (an assembled M4B, an EPUB, a PDF).
  whole @2;
  # The edition's cover image.
  cover @3;
  # The store's own catalog record of the title, as JSON, when the host asked
  # for it (`FetchOptions.saveMetadataJson`). The host stores it beside the
  # audio as `<name>.metadata.json` and never parses it.
  catalogRecord @4;
  # The account's clips, notes and bookmarks for the title, as JSON, when the
  # host asked for them (`FetchOptions.downloadClipsBookmarks`). The host
  # stores it beside the audio as `<name>.clips.json` and never parses it.
  annotations @5;
  # A ZIP or tar archive of ordered parts, as the store hands it out. The
  # host expands it in its confined media worker, under the fetch's byte
  # budget, and the archive's audio entries, in entry-name order, become
  # `part`s in its place (each titled by its file name without the
  # extension). Other entries are dropped; an archive with no audio entry
  # fails the fetch. Counts as a part: a reply may not also carry `whole`.
  archive @6;
  # The PDF the store sells with the title (maps, figures), when the host
  # asked for it (`FetchOptions.downloadPdf`), at most one. The guest
  # downloads it under its own network grant; the host never opens an
  # address a guest names. Not the edition itself: a reply still needs a
  # `part` or a `whole`. A body that fails, or that is no PDF, costs the
  # title its PDF and nothing else, so list it last.
  companionPdf @7;
}

# What a storefront's chapter markers mark (`PlainFetch.chapterKind`).
enum ChapterKind {
  # The storefront does not say.
  unknown @0;
  # Literary chapters: what a listener would call the book's chapters.
  chapters @1;
  # Track or part boundaries: where the store cut its files, which need
  # not fall on a chapter.
  tracks @2;
}

# One chapter marker of a fetched title.
struct ChapterMarker {
  # Chapter title.
  title @0 :Text;
  # Chapter start offset in milliseconds from the beginning of the title.
  startMs @1 :UInt64;
}

# Success payload of `ContentSource.listAccounts`.
struct SourceAccounts {
  # Accounts the guest knows about.
  accounts @0 :List(SourceAccount);
}

# Result union of `ContentSource.listAccounts`.
struct SourceAccountsReply {
  union {
    # Success: account list.
    ok @0 :SourceAccounts;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Catalog search ordering.
enum CatalogSort {
  # Storefront relevance ranking (default).
  relevance @0;
  # Most popular first.
  popularity @1;
  # Highest rated first.
  rating @2;
  # Alphabetical by title.
  title @3;
  # Alphabetical by author.
  author @4;
}

# Catalog search facet restricting which field the query matches.
enum CatalogField {
  # Match any field.
  any @0;
  # Match author names.
  author @1;
  # Match narrator names.
  narrator @2;
  # Match series names.
  series @3;
  # Match genre / category labels.
  genre @4;
}

# Params of `ContentSource.searchCatalog`.
struct SearchCatalogParams {
  # Free-text search query.
  query @0 :Text;
  # Storefront region / marketplace code; empty means the guest default.
  region @1 :Text;
  # Maximum hits to return; 0 means the storefront default (20 hits).
  limit @2 :UInt32;
  # 1-based page for storefronts that page.
  page @3 :UInt32;
  # Sort order.
  sort @4 :CatalogSort;
  # Facet restriction.
  field @5 :CatalogField;
  # Preferred content language (soft-prioritize; e.g. `en`).
  language @6 :Text $optional;
}

# Params of `ContentSource.expandCandidates`. Seed fields identify a known
# title; the guest returns related catalog hits.
struct ExpandCandidatesParams {
  # Source plugin id hint when expanding across storefronts.
  source @0 :Text;
  # Seed storefront product id.
  productId @1 :Text;
  # Seed title text.
  title @2 :Text;
  # Seed authors string.
  authors @3 :Text $optional;
  # Seed narrators string.
  narrators @4 :Text $optional;
  # Seed series name.
  series @5 :Text $optional;
  # Seed series ASIN when known.
  seriesAsin @6 :Text $optional;
  # Seed Amazon ASIN.
  asin @7 :Text $optional;
  # Seed ISBN.
  isbn @8 :Text $optional;
  # Storefront region / marketplace code.
  region @9 :Text;
  # Maximum candidates to return; the host always sends an explicit value.
  limit @10 :UInt32;
}

# Params of `ContentSource.purchaseHint`. At least one identity field
# (`productId` / `asin` / `isbn` / title+authors) should be set; guests may
# return `invalid_params` when none are usable.
struct PurchaseHintParams {
  # Storefront product id when known.
  productId @0 :Text $optional;
  # Title text for fuzzy lookup.
  title @1 :Text $optional;
  # Authors string for fuzzy lookup.
  authors @2 :Text $optional;
  # Amazon ASIN when known.
  asin @3 :Text $optional;
  # ISBN when known.
  isbn @4 :Text $optional;
  # Storefront region / marketplace code.
  region @5 :Text;
  # When true, guests should include live price fields when available.
  withPrice @6 :Bool;
  # How the host asks the store to find the title. `unspecified` (an older
  # host) leaves the guest free to use any field, as before.
  lookup @7 :PriceLookup;
}

# How a purchase-hint query names the title to price.
enum PriceLookup {
  # Any field may be used, strongest first (older hosts).
  unspecified @0;
  # `productId` names the store's own product; answer for it alone.
  product @1;
  # `isbn` names the edition; answer for that exact ISBN or not found.
  # Sent only to a store that declared `CatalogCapabilities.priceByIsbn`.
  isbn @2;
  # `asin` names the edition; answer for that exact ASIN or not found.
  # Sent only to a store that declared `CatalogCapabilities.priceByAsin`.
  asin @3;
  # Search by `title` and `authors`, and return every priced listing the
  # search matched in `PurchaseHintResult.records`, so the host can place
  # each one in the library model and keep only the recording it asked for.
  title @4;
}

# Params of `ContentSource.listDeals`.
struct ListDealsParams {
  # Maximum number of deals to return; guest default when 0.
  limit @0 :UInt32 $optional;
}

# Params of `ContentSource.catalogDetail`.
struct CatalogDetailParams {
  # Store product id (Libro ISBN or ISBN-slug).
  productId @0 :Text;
  # ISBN when it differs from `productId`.
  isbn @1 :Text $optional;
}

# Params of `ContentSource.revokeAccount`. The host sends the credentials it
# is about to delete so the guest can sign the device out at the store.
struct RevokeAccountParams {
  # Account being revoked.
  accountId @0 :Text;
  # Decrypted credential blob for this account, exactly as login returned
  # it; never log it. Empty when none is stored.
  credentials @1 :Data $optional;
}

# Whether an edition is abridged.
enum Abridgement {
  # The storefront did not say.
  unknown @0;
  # Unabridged edition.
  unabridged @1;
  # Abridged edition.
  abridged @2;
}

# Whether a store sells an edition for its membership credits.
enum CreditSale {
  # The storefront did not say, or has no credits.
  unknown @0;
  # The edition can be bought with credits.
  accepted @1;
  # The store has credits, but does not take them for this edition.
  refused @2;
}

# Whether an edition is marked as explicit (adult) content. A patron scope
# can hide explicit editions; `unknown` and `clean` editions stay visible.
enum Explicitness {
  # The storefront or file did not say.
  unknown @0;
  # Marked as not explicit.
  clean @1;
  # Marked as explicit (adult) content.
  explicit @2;
}

# One catalog / candidate hit returned by `searchCatalog`,
# `expandCandidates`, `listDeals`, and `catalogDetail`.
struct CatalogHit {
  # Storefront product / SKU id.
  productId @0 :Text;
  # Primary title.
  title @1 :Text;
  # Storefront product page URL.
  url @2 :Text $optional;
  # Cover image URL.
  coverUrl @3 :Text $optional;
  # Hit origin label (plugin id or storefront name).
  origin @4 :Text;
  # Subtitle when distinct from `title`.
  subtitle @5 :Text $optional;
  # Long description / blurb when fetched.
  description @6 :Text $optional;
  # Publisher name when known.
  publisher @7 :Text $optional;
  # Runtime in whole minutes.
  lengthMinutes @8 :Int64 $optional;
  # Publication date string as provided by the storefront.
  publishedAt @9 :Text $optional;
  # Genre labels as the source gives them, ladders whole.
  genres @10 :List(GenreLabel);
  # Content language code when known.
  language @11 :Text $optional;
  # What someone without an account at the store pays now, in minor units of
  # `currency`: cents for most, whole yen for `JPY`, which has none.
  priceCents @12 :Int64 $optional;
  # ISO currency code for `priceCents`.
  currency @13 :Text $optional;
  # Pre-formatted price for display.
  priceLabel @14 :Text $optional;
  # Aggregate rating when known.
  ratingOverall @15 :Float64 $optional;
  # Number of ratings when known.
  ratingCount @16 :Int64 $optional;
  # Whether the edition is abridged when the storefront says so.
  abridgement @17 :Abridgement;
  # Kind of work the hit is.
  workKind @18 :WorkKind;
  # How the work is realised in this edition.
  expressionKind @19 :ExpressionKind;
  # Carrier of this edition.
  mediaKind @20 :MediaKind;
  # External identifiers (ISBN, ASIN, OpenLibrary ids).
  identifiers @21 :List(Identifier);
  # Credited contributors in billing order.
  credits @22 :List(Credit);
  # Series the work belongs to.
  seriesEntries @23 :List(SeriesEntry);
  # Product id of the parent podcast show, for a podcast episode.
  parentProductId @24 :Text $optional;
  # The storefront's own rank for this hit in `searchCatalog` results:
  # 1-based position in the store's ordering for the requested sort across
  # all pages (page 2 of 20-hit pages starts at 21), or a store-wide
  # popularity rank when the store has one. 0 means unranked. Catalog search
  # merges stores by it for relevance and popularity sorts and puts unranked
  # hits after ranked ones. Other catalog methods leave it 0.
  rankHint @25 :UInt32 $optional;
  # Whether the storefront marks the edition explicit (adult) content.
  explicitness @26 :Explicitness;
  # Absolute `https://` URL of a short audio sample of this edition that
  # the storefront offers publicly (a few minutes, in any format the media
  # worker decodes). The host never hands it to a client: a book's details
  # play it through a same-origin path, fetched by a `mediaDownload` plugin with
  # `media = audio` and re-encoded in the media worker. Empty when the store
  # has none.
  sampleUrl @27 :Text $optional;
  # What `priceCents` is reduced from while a sale open to everyone runs, in
  # minor units. Absent when the price is the store's usual one. A member
  # price is not a sale.
  regularPriceCents @28 :Int64 $optional;
  # Pre-formatted regular price.
  regularPriceLabel @29 :Text $optional;
  # When the sale ends, as an RFC 3339 time, when the store says.
  saleEndsAt @30 :Text $optional;
  # Whole credits the store takes for the edition. Set it only from what
  # the store reports, never as an assumed 1.
  creditPrice @31 :Int64 $optional;
  # Whether the store sells the edition for credits. A `creditPrice` counts
  # as `accepted`.
  creditSale @32 :CreditSale $optional;
  # Member or cart price in minor units, when the store tells it apart from
  # `priceCents`.
  memberPriceCents @33 :Int64 $optional;
  # Pre-formatted member price.
  memberPriceLabel @34 :Text $optional;
}

# Success payload of the catalog list methods.
struct CatalogHits {
  # Hits in storefront order.
  hits @0 :List(CatalogHit);
}

# Result union of `searchCatalog` / `expandCandidates` / `listDeals`.
struct CatalogHitsReply {
  union {
    # Success: catalog hits.
    ok @0 :CatalogHits;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `ContentSource.catalogDetail`.
struct CatalogDetail {
  # False when the product is unknown to the storefront (`hit` is empty).
  found @0 :Bool;
  # Full catalog record when `found`.
  hit @1 :CatalogHit;
}

# Result union of `ContentSource.catalogDetail`.
struct CatalogDetailReply {
  union {
    # Success: detail record or not-found marker.
    ok @0 :CatalogDetail;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `ContentSource.listSeries`.
struct ListSeriesParams {
  # The store's own id for the series, as its `SeriesEntry.storeSeriesId`
  # gave it; never empty.
  storeSeriesId @0 :Text;
  # The series name the host knows it by; a hint only.
  name @1 :Text $optional;
  # Storefront region / marketplace code.
  region @2 :Text;
  # 1-based page; 0 means the first.
  page @3 :UInt32;
  # Maximum books per page; 0 means the storefront default.
  limit @4 :UInt32;
}

# Params of `ContentSource.listContributor`.
struct ListContributorParams {
  # The store's own id for the contributor, as its
  # `Credit.storeContributorId` gave it; never empty.
  storeContributorId @0 :Text;
  # The name the host knows the contributor by; a hint only.
  name @1 :Text $optional;
  # The role the host is filling (an author's or a narrator's books); a hint
  # for stores that list them apart.
  role @2 :CreditRole;
  # Storefront region / marketplace code.
  region @3 :Text;
  # 1-based page; 0 means the first.
  page @4 :UInt32;
  # Maximum books per page; 0 means the storefront default.
  limit @5 :UInt32;
}

# What a store says about a series or contributor itself.
struct EntityProfile {
  # The name as the store prints it.
  name @0 :Text $optional;
  # The store's description of a series, or biography of a person.
  description @1 :Text $optional;
  # Absolute `https://` URL of the series' artwork or the person's photo.
  imageUrl @2 :Text $optional;
  # The store's page for the series or person.
  url @3 :Text $optional;
}

# Success payload of `listSeries` and `listContributor`.
struct EntityListing {
  # False when the store does not know the id (`hits` is empty).
  found @0 :Bool;
  # The store's text for the series or person.
  profile @1 :EntityProfile;
  # One page of the entity's books, in the store's order (series order for a
  # series). Each hit carries its credits and series entries, so the host
  # places it in the series or under the person.
  hits @2 :List(CatalogHit);
  # The next page to ask for; 0 when this is the last.
  nextPage @3 :UInt32 $optional;
  # How many books the store lists for the entity, when it says.
  total @4 :UInt32 $optional;
}

# Result union of `listSeries` / `listContributor`.
struct EntityListingReply {
  union {
    # Success: one page of the entity's books.
    ok @0 :EntityListing;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# What kind of list a feed is, so the host can word and place its shelf.
enum FeedKind {
  # Not set; the host treats the feed as `editorial`.
  unspecified @0;
  # A sales chart: a bestseller list or a store's top sellers.
  bestseller @1;
  # Discounted or free books for a while.
  deals @2;
  # Books picked by editors, staff or critics.
  editorial @3;
  # Books that won or were shortlisted for an award.
  award @4;
}

# Who publishes a feed's list, as its shelf credits it.
struct FeedAttribution {
  # The credit line shown under the shelf heading ("Data from ...") as its
  # subtitle.
  label @0 :Text;
  # Absolute `https://` URL of the list's own page: a host name (no IP
  # address, so the last label is not a number), an optional port up to
  # 65535, no user info. The host stores it with the feed; Discover does
  # not link it yet.
  url @1 :Text $optional;
}

# One feed a storefront offers.
struct FeedDescriptor {
  # The store's stable id for the feed, unique within the plugin (for
  # example `hardcover-fiction`); the host keys the shelf by it. Never empty.
  feedId @0 :Text;
  # Shelf heading, as readers know the list.
  title @1 :Text;
  # One-line description of the list. The host stores it; a feed shelf's
  # subtitle is the attribution label for now.
  subtitle @2 :Text $optional;
  # What kind of list it is.
  kind @3 :FeedKind;
  # Region / marketplace codes the feed is published for (`us`, `de`, ...);
  # empty when it is not regional.
  regions @4 :List(Text);
  # Content language codes the list's books are mostly in; empty when mixed
  # or unknown.
  languages @5 :List(Text);
  # How often the list changes, in hours: the host reuses its last answer
  # for this long before reading the list again. The host honours 24 to
  # 720 hours: shorter is read as 24 (never more often than daily), longer
  # as 720 (30 days). Absent or 0 means 24.
  refreshEveryHours @6 :UInt32 $optional;
  # The credit the shelf shows.
  attribution @7 :FeedAttribution;
  # Carriers the list's entries are (print, ebook, audio). The host places
  # print and ebook entries, and every entry of a catalog-only storefront,
  # under their works by ISBN and shows the audio editions found there.
  mediaKinds @8 :List(MediaKind);
}

# Success payload of `listFeeds`.
struct FeedList {
  # Feeds in the order the store suggests showing them.
  feeds @0 :List(FeedDescriptor);
}

# Result union of `listFeeds`.
struct FeedListReply {
  union {
    # Success: the feeds this install offers.
    ok @0 :FeedList;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `ContentSource.readFeed`.
struct ReadFeedParams {
  # A `FeedDescriptor.feedId` from `listFeeds`; never empty.
  feedId @0 :Text;
  # Region / marketplace code to answer for; empty for the feed's default.
  region @1 :Text;
  # Opaque cursor from the previous page's `nextCursor`; empty for the first.
  cursor @2 :Text;
  # Maximum entries per page; 0 means the store default.
  limit @3 :UInt32;
}

# One book on a feed.
struct FeedEntry {
  # 1-based position on the list as published. Entries with the same rank
  # are tied.
  rank @0 :UInt32;
  # The book's rank on the previous edition of the list; 0 when it is new
  # or the list does not say.
  previousRank @1 :UInt32 $optional;
  # Weeks (or editions) the book has been on the list; 0 when unknown.
  weeksOnList @2 :UInt32 $optional;
  # The book as the list describes it. The shelf places it by its store
  # edition (this storefront and `productId`). An audio entry is recorded
  # as a catalog listing like any search hit, so the catalog resolver
  # joins it to a work by its identifiers (ISBN, ASIN, Open Library ids)
  # or, with none that match, by a unique title and author match. Matching
  # print or ebook entries to audio editions goes by identifiers only and
  # is not done yet.
  hit @3 :CatalogHit;
}

# Success payload of `readFeed`.
struct FeedPage {
  # Publication date of this edition of the list (`YYYY-MM-DD`); empty when
  # the list is not dated.
  listDate @0 :Text $optional;
  # Entries in list order.
  entries @1 :List(FeedEntry);
  # Cursor for the next page; empty when this is the last.
  nextCursor @2 :Text $optional;
}

# Result union of `readFeed`.
struct FeedPageReply {
  union {
    # Success: one page of the feed.
    ok @0 :FeedPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Purchase hint for SPA / CLI purchase deep-links.
struct PurchaseHint {
  # Storefront product id.
  productId @0 :Text;
  # Title when resolved.
  title @1 :Text $optional;
  # Purchase or product-page URL.
  url @2 :Text $optional;
  # Current price in minor units of `currency`: cents for most, whole yen
  # for `JPY`, which has none.
  priceCents @3 :Int64 $optional;
  # ISO currency code for price fields.
  currency @4 :Text $optional;
  # Pre-formatted current price.
  priceLabel @5 :Text $optional;
  # What someone without an account at the store pays, in minor units: the
  # sale price while a sale open to everyone runs.
  listPriceCents @6 :Int64 $optional;
  # Pre-formatted list price.
  listPriceLabel @7 :Text $optional;
  # Member / Plus price in minor units.
  memberPriceCents @8 :Int64 $optional;
  # Pre-formatted member price.
  memberPriceLabel @9 :Text $optional;
  # What `listPriceCents` is reduced from while a sale open to everyone runs, in
  # minor units. Absent when the price is the store's usual one. A member
  # price is not a sale.
  regularPriceCents @10 :Int64 $optional;
  # Pre-formatted regular price.
  regularPriceLabel @11 :Text $optional;
  # When the sale ends, as an RFC 3339 time, when the store says.
  saleEndsAt @12 :Text $optional;
  # Whole credits the store takes for the edition. Set it only from what
  # the store reports, never as an assumed 1.
  creditPrice @13 :Int64 $optional;
  # Whether the store sells the edition for credits. A `creditPrice` counts
  # as `accepted`.
  creditSale @14 :CreditSale $optional;
}

# Success payload of `ContentSource.purchaseHint`.
struct PurchaseHintResult {
  # False when the guest could not resolve the title (`hint` is empty).
  found @0 :Bool;
  # Purchase hint when `found`.
  hint @1 :PurchaseHint;
  # Every priced listing a title search matched (`lookup = title`), each
  # with its full catalog record, so the host can tell recordings apart by
  # identifiers, credits and kinds rather than by title. Empty for other
  # lookups and for guests that do not return records; `hint` then stays
  # the answer.
  records @2 :List(PricedRecord);
  # True when the guest did not finish looking this title up: it ran out of
  # time before starting, or the store did not answer. Not the same as
  # `found = false`, which says the store does not sell the title. The host
  # shows what is here and asks again later. A batch answers the titles it
  # did not reach with `incomplete` alone set.
  incomplete @3 :Bool;
}

# One priced listing returned by a title search.
struct PricedRecord {
  # The listing's catalog record: identifiers, credits, kinds, language.
  record @0 :CatalogHit;
  # Its purchase link and prices, as `PurchaseHint` carries them.
  hint @1 :PurchaseHint;
}

# Result union of `ContentSource.purchaseHint`.
struct PurchaseHintReply {
  union {
    # Success: hint or not-found marker.
    ok @0 :PurchaseHintResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `ContentSource.purchaseHints`: the titles to price together.
struct PurchaseHintsParams {
  # One query per title, each as for `purchaseHint`; at most `maxListPage`.
  queries @0 :List(PurchaseHintParams);
}

# Success payload of `ContentSource.purchaseHints`.
struct PurchaseHintsResult {
  # One answer per query, in the order the queries were sent.
  results @0 :List(PurchaseHintResult);
}

# Result union of `ContentSource.purchaseHints`. A whole-batch `err` (for
# example `rateLimited`) applies to every query in it.
struct PurchaseHintsReply {
  union {
    # Success: an answer per query.
    ok @0 :PurchaseHintsResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Audio codec of a stream a store offers (`QualityOffer.codec`). Spelled as
# the host's probed codecs are, so an offer compares with a held file.
enum OfferedCodec {
  # The store did not say; the host never upgrades to an unknown codec.
  unknown @0;
  # MPEG-4 AAC, lossy.
  aac @1;
  # Apple Lossless.
  alac @2;
  # FLAC, lossless.
  flac @3;
  # MPEG audio layer III (or I / II), lossy.
  mp3 @4;
  # Opus, lossy.
  opus @5;
  # Vorbis, lossy.
  vorbis @6;
  # Dolby Digital Plus (E-AC-3), lossy.
  eac3 @7;
  # Dolby AC-4, lossy.
  ac4 @8;
}

# AAC profile of an offered AAC stream (`QualityOffer.aacProfile`).
enum OfferedAacProfile {
  # Not AAC, or the store did not say.
  unknown @0;
  # AAC-LC.
  lc @1;
  # HE-AAC (AAC-LC plus SBR).
  he @2;
  # HE-AAC v2 (SBR plus parametric stereo).
  heV2 @3;
  # xHE-AAC (USAC).
  xhe @4;
}

# The stream one account would download for a title today.
struct QualityOffer {
  # Codec of the offered stream.
  codec @0 :OfferedCodec;
  # AAC profile when `codec` is `aac`; `unknown` otherwise.
  aacProfile @1 :OfferedAacProfile;
  # Average bitrate in kbit/s; zero when unknown.
  bitrateKbps @2 :UInt32 $optional;
  # Sample rate in Hz; zero when unknown.
  sampleRateHz @3 :UInt32 $optional;
  # Channel count; zero when unknown.
  channels @4 :UInt32 $optional;
}

# Params of `ContentSource.qualityOffers`: the titles one account holds.
struct QualityOffersParams {
  # Account whose download would be made.
  accountId @0 :Text;
  # Decrypted credential blob for this account; never log it. Empty when
  # none is stored.
  credentials @1 :Data $optional;
  # The instance's settings as `application/json` (bitrate tier and the
  # like, which change what a download gets).
  sourceConfig @2 :ExtensibleConfig;
  # Store product ids, as the account's scan listed them; at most
  # `maxListPage`.
  titleIds @3 :List(Text);
  # The fetch options a download would carry (DRM path, xHE-AAC), so the
  # answer names what that download would get.
  fetch @4 :FetchOptions;
  # As `AccountCredential.refreshKeptElsewhere`, for `credentials`.
  refreshKeptElsewhere @5 :Bool;
}

# One title's answer in `QualityOffersResult`.
struct TitleQualityOffer {
  # False when the store could not say for this title (`offer` is empty).
  found @0 :Bool;
  # What a download would get, when `found`.
  offer @1 :QualityOffer;
}

# Success payload of `ContentSource.qualityOffers`.
struct QualityOffersResult {
  # One answer per title id, in the order they were sent. A short list
  # leaves the rest unanswered.
  offers @0 :List(TitleQualityOffer);
  # The account's credentials as the guest holds them after refreshing them
  # during the call, as in `ScanPage.refreshedCredentials`. Empty when
  # nothing changed.
  refreshedCredentials @1 :Data $optional;
}

# Result union of `ContentSource.qualityOffers`. A whole-batch `err` (for
# example `rateLimited`) applies to every title in it.
struct QualityOffersReply {
  union {
    # Success: an answer per title.
    ok @0 :QualityOffersResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `RemoteLibrary.scanLibrary` (remote library sync).
struct ScanLibraryParams {
  # When true, force a full rescan even if the guest would otherwise
  # incremental-sync.
  force @0 :Bool;
}

# Params of `Oidc.authenticateUser`.
struct AuthenticateUserParams {
  # Integration username / login id.
  username @0 :Text;
  # Integration password; never logged by the host.
  password @1 :Text;
}

# One external user observed by an integration. The host may mint claim
# tickets without exposing portal details to the guest.
struct ExternalUser {
  # Integration provider id (often the plugin id).
  provider @0 :Text;
  # Provider-scoped user id.
  externalUserId @1 :Text;
  # Display name for UI.
  displayName @2 :Text $optional;
  # Ephemeral remote token (e.g. ABS JWT). Guest-to-host only; never
  # persisted.
  accessToken @3 :Text $optional;
}

# Result union of `Oidc.authenticateUser`.
struct ExternalUserReply {
  union {
    # Success: verified external user.
    ok @0 :ExternalUser;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `RemoteLibrary.pollEvents`: signals for the host to kick
# off workflows.
struct EventPollResult {
  # Newly observed external users since the last poll.
  users @0 :List(ExternalUser);
}

# Result union of `RemoteLibrary.pollEvents`.
struct EventPollReply {
  union {
    # Success: observed users.
    ok @0 :EventPollResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One listening-progress row. The host upserts into `listening_progress`
# tagged with the plugin id; plugins never open the library DB.
struct ListeningProgress {
  # Provider-scoped user id.
  externalUserId @0 :Text;
  # Provider-scoped item / library id.
  externalItemId @1 :Text;
  # Bookclerk identity row id when already linked.
  identityId @2 :Int64 $optional;
  # Title text when known.
  title @3 :Text $optional;
  # Authors string when known.
  authors @4 :Text $optional;
  # Amazon ASIN when known.
  asin @5 :Text $optional;
  # ISBN when known.
  isbn @6 :Text $optional;
  # Fractional progress in `0.0..=1.0` when the provider reports it.
  progress @7 :Float64 $optional;
  # Current playback position in seconds.
  currentTimeSeconds @8 :Float64 $optional;
  # Total duration in seconds when known.
  durationSeconds @9 :Float64 $optional;
  # When true, the provider marks the item finished.
  isFinished @10 :Bool;
  # Last listen timestamp as unix milliseconds (UTC).
  lastListenedAtUnixMs @11 :UInt64 $optional;
}

# Success payload of `RemoteLibrary.syncListening`.
struct SyncListeningResult {
  # Progress snapshots to upsert.
  items @0 :List(ListeningProgress);
}

# Result union of `RemoteLibrary.syncListening`.
struct SyncListeningReply {
  union {
    # Success: progress snapshots.
    ok @0 :SyncListeningResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Guest-published domain event (`EventPublisher.publish`). The host stamps
# `eventId`, `source` (the plugin id), and `accountId` from the invocation;
# guests cannot forge either.
struct PluginEvent {
  # Snake_case event type; must be listed in `[[events.producers]]`.
  eventType @0 :Text;
  # Schema version of `payload`, owned by the event type.
  schemaVersion @1 :UInt32;
  # Producer idempotency key, unique per (account, source, eventType) in the
  # outbox; a repeat returns `PublishOk.duplicate = true` with the earlier id.
  # Empty publishes unconditionally.
  deduplicationKey @2 :Text;
  # Encoded event payload; at most `maxEventPayloadBytes`.
  payload @3 :Data;
  # When the producer observed the fact; zero means "now" on the host clock.
  occurredAtUnixMs @4 :UInt64;
  # Trace correlation id; empty inherits `Invocation.correlationId`.
  correlationId @5 :Text;
  # Id of the event or command that caused this one; empty inherits
  # `Invocation.causationId`.
  causationId @6 :Text;
}

# Success payload of `EventPublisher.publish`.
struct PublishOk {
  # Outbox event id (new or the earlier row when `duplicate`).
  eventId @0 :Text;
  # True when `deduplicationKey` matched an existing outbox row.
  duplicate @1 :Bool;
}

# Result union of `EventPublisher.publish`.
struct PublishReply {
  union {
    # Success: outbox row identity.
    ok @0 :PublishOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Identity of one `PluginWorker.open` invocation. The host issues ids; guests
# echo `correlationId` / `causationId` onto published events.
struct Invocation {
  # Unique host-issued invocation id.
  id @0 :Text;
  # Account scope; empty for operator / host-wide invocations.
  accountId @1 :Text;
  # UTC Unix milliseconds; zero when the invocation has no deadline. The host
  # fence is authoritative.
  deadlineUnixMs @2 :UInt64;
  # Trace correlation id; empty when none.
  correlationId @3 :Text;
  # Id of the event or command that caused this invocation; empty when none.
  causationId @4 :Text;
  # What the host opens the entrypoints for. `provision` opens an instance
  # that may not be configured yet: `CONFIG` and `SECRETS` hold what is
  # stored so far, required settings may be missing, and the host calls
  # only `Entrypoints.provisioning`.
  purpose @5 :InvocationPurpose;
}

# Why the host opens a plugin's entrypoints (`Invocation.purpose`).
enum InvocationPurpose {
  # Ordinary work: every required setting is set.
  serve @0;
  # Guided setup (`Entrypoints.provisioning`): settings may be incomplete.
  provision @1;
}

# One message on a Workers-style queue, delivered by `QueueConsumer.queue`.
struct QueueMessage {
  # Outbox row id; stable across redeliveries.
  id @0 :Text;
  # When the producer sent the message (UTC Unix milliseconds).
  timestampUnixMs @1 :UInt64;
  # Encoded body; at most `maxEventPayloadBytes`.
  body @2 :Data;
  # Body encoding: `json`, `text`, or `bytes`.
  contentType @3 :Text;
  # Delivery counter, starting at 1.
  attempts @4 :UInt32;
  # Producer plugin id; empty when the host sent it.
  source @5 :Text;
}

# One `QueueConsumer.queue` delivery: messages from one queue in send order.
struct QueueBatch {
  # Queue the messages were sent to.
  queue @0 :Text;
  # Messages in delivery order; the reply carries one `QueueResult` per entry.
  messages @1 :List(QueueMessage);
}

# Redeliver a queue message later.
struct QueueRetry {
  # Seconds before redelivery; zero applies the consumer's `retry_delay`.
  delaySeconds @0 :UInt32;
  # Short human reason.
  reason @1 :Text;
}

# Per-message outcome inside a `QueueConsumer.queue` batch reply.
struct QueueResult {
  union {
    # Handled; the host marks the message delivered.
    ack @0 :Void;
    # Redeliver later.
    retry @1 :QueueRetry;
  }
}

# Success payload of `QueueConsumer.queue`: exactly one entry per
# `QueueBatch.messages` entry, in order. A short list is a host-side error
# and the missing tail is retried.
struct QueueBatchOk {
  # Per-message outcomes in delivery order.
  results @0 :List(QueueResult);
}

# Result union of `QueueConsumer.queue`.
struct QueueBatchReply {
  union {
    # Success: per-message outcomes.
    ok @0 :QueueBatchOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One message to send through a `[[queues.producers]]` binding.
struct QueueSendMessage {
  # Encoded body; at most `maxEventPayloadBytes`.
  body @0 :Data;
  # Body encoding: `json` (default when empty), `text`, or `bytes`.
  contentType @1 :Text;
  # Seconds before the message may be delivered; zero means now.
  delaySeconds @2 :UInt32;
}

# Success payload of `QueueProducer.send` / `sendBatch`.
struct QueueSendOk {
  # Outbox row ids in send order.
  messageIds @0 :List(Text);
}

# Result union of `QueueProducer.send` / `sendBatch`.
struct QueueSendReply {
  union {
    # Success: the ids the host assigned.
    ok @0 :QueueSendOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Expiration and metadata for `KvNamespace.put`.
struct KvPutOptions {
  # Absolute expiry (UTC Unix milliseconds); zero means none.
  expirationUnixMs @0 :UInt64;
  # Relative expiry in seconds from the write; zero means none. Ignored when
  # `expirationUnixMs` is set.
  expirationTtlSeconds @1 :UInt64;
  # Opaque JSON metadata text, at most `maxKvMetadataBytes`; empty means none.
  metadata @2 :Text;
}

# Success payload of `KvNamespace.get`.
struct KvGetOk {
  # True when the key exists and has not expired.
  found @0 :Bool;
  # Stored value; empty when not found.
  value @1 :Data;
  # Stored metadata JSON text; empty when none.
  metadata @2 :Text;
  # Absolute expiry (UTC Unix milliseconds); zero means none.
  expirationUnixMs @3 :UInt64;
}

# Result union of `KvNamespace.get`.
struct KvGetReply {
  union {
    # Success: the value, when found.
    ok @0 :KvGetOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `KvNamespace.put`.
struct KvPutOk {
  # Effective absolute expiry (UTC Unix milliseconds); zero means none.
  expirationUnixMs @0 :UInt64;
}

# Success payload of `KvNamespace.delete`.
struct KvDeleteOk {
  # True when a live value existed before the delete.
  existed @0 :Bool;
}

# Result union of `KvNamespace.put`.
struct KvPutReply {
  union {
    # Success: the write is durable.
    ok @0 :KvPutOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `KvNamespace.delete`.
struct KvDeleteReply {
  union {
    # Success: the key is gone (or never existed).
    ok @0 :KvDeleteOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Page request for `KvNamespace.list`.
struct KvListOptions {
  # Only keys starting with this prefix; empty means all.
  prefix @0 :Text;
  # Opaque cursor from a previous page; empty means the first page.
  cursor @1 :Text;
  # Most keys to return; zero means the host default, at most `maxListPage`.
  limit @2 :UInt32;
}

# One key on a `KvNamespace.list` page.
struct KvListKey {
  # Key name.
  key @0 :Text;
  # Stored metadata JSON text; empty when none.
  metadata @1 :Text;
  # Absolute expiry (UTC Unix milliseconds); zero means none.
  expirationUnixMs @2 :UInt64;
}

# Success payload of `KvNamespace.list`.
struct KvListOk {
  # Keys in lexical order.
  keys @0 :List(KvListKey);
  # True when no further page exists.
  listComplete @1 :Bool;
  # Cursor for the next page; empty when `listComplete`.
  cursor @2 :Text;
}

# Result union of `KvNamespace.list`.
struct KvListReply {
  union {
    # Success: one page of keys.
    ok @0 :KvListOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One fire of a `[triggers] crons` schedule (`scheduled(controller)`).
struct ScheduledController {
  # The schedule that fired, normalized to single spaces (`0 3 * * MON`).
  cron @0 :Text;
  # Fire time, UTC unix milliseconds (always a whole minute). Retries of
  # one fire keep it.
  scheduledTime @1 :UInt64;
  # Durable id of this fire, stable across retries; dedupe on it.
  fireId @2 :Text;
  # Failure attempt, starting at 1.
  attempt @3 :UInt32;
  # UTC unix milliseconds. Host fence/lease is authoritative; this hint must
  # not outlive the fence.
  deadlineUnixMs @4 :UInt64;
}

# Params of `MetadataProvider.lookup`.
struct MetadataLookupParams {
  # Identifiers naming the wanted edition or work; never empty. A provider
  # ignores schemes it does not serve.
  identifiers @0 :List(Identifier);
  # Marketplace to answer for (`us`, `uk`, ...) when the provider is
  # regional.
  marketplace @1 :Text $optional;
  # Most records to return; the provider picks a small default when absent.
  limit @2 :UInt32 $optional;
  # The account this provider looks up as, for a provider whose manifest
  # declares `[metadata] account = "lookup"`: the sealed credential of the
  # account its `type = "account"` setting names. Empty (`accountId` "")
  # for every other provider and when no account is chosen; never log it.
  credential @3 :AccountCredential;
}

# Params of `MetadataProvider.search`.
struct MetadataSearchParams {
  # Title to match; never empty.
  title @0 :Text;
  # Author display name to narrow the match when known.
  author @1 :Text $optional;
  # Preferred content language code when known.
  language @2 :Text $optional;
  # Marketplace to answer for when the provider is regional.
  marketplace @3 :Text $optional;
  # Most records to return; the provider picks a small default when absent.
  limit @4 :UInt32 $optional;
  # The account this provider looks up as, for a provider whose manifest
  # declares `[metadata] account = "lookup"`: the sealed credential of the
  # account its `type = "account"` setting names. Empty (`accountId` "")
  # for every other provider and when no account is chosen; never log it.
  credential @5 :AccountCredential;
}

# Params of `MetadataProvider.chapters`.
struct MetadataChaptersParams {
  # Identifiers of one edition (an ASIN for Audnexus); never empty.
  identifiers @0 :List(Identifier);
  # Marketplace to answer for when the provider is regional.
  marketplace @1 :Text $optional;
  # The account this provider looks up as, for a provider whose manifest
  # declares `[metadata] account = "lookup"`: the sealed credential of the
  # account its `type = "account"` setting names. Empty (`accountId` "")
  # for every other provider and when no account is chosen; never log it.
  credential @2 :AccountCredential;
}

# One edition as a metadata provider describes it: the same structured
# fields as `CatalogHit`, without store pricing.
struct MetadataRecord {
  # Primary title.
  title @0 :Text;
  # Subtitle when distinct from `title`.
  subtitle @1 :Text $optional;
  # Long description / blurb when known.
  description @2 :Text $optional;
  # Cover image URL.
  coverUrl @3 :Text $optional;
  # The provider's page for this record.
  url @4 :Text $optional;
  # Publisher name when known.
  publisher @5 :Text $optional;
  # Runtime in whole minutes when known.
  lengthMinutes @6 :UInt32 $optional;
  # Publication date string as the provider prints it.
  publishedAt @7 :Text $optional;
  # Genre labels as the source gives them, ladders whole.
  genres @8 :List(GenreLabel);
  # Content language code when known.
  language @9 :Text $optional;
  # Whether the edition is abridged when the provider says so.
  abridgement @10 :Abridgement;
  # Kind of work the record describes.
  workKind @11 :WorkKind;
  # How the work is realised in this edition.
  expressionKind @12 :ExpressionKind;
  # Carrier of this edition.
  mediaKind @13 :MediaKind;
  # External identifiers (ISBN, ASIN, OpenLibrary ids).
  identifiers @14 :List(Identifier);
  # Credited contributors in billing order.
  credits @15 :List(Credit);
  # Series the work belongs to.
  seriesEntries @16 :List(SeriesEntry);
  # Aggregate rating when the provider publishes one; a finite number
  # (the host refuses an `editions` reply carrying NaN or an infinity).
  ratingOverall @17 :Float64 $optional;
  # Number of ratings behind `ratingOverall` when known.
  ratingCount @18 :UInt32 $optional;
}

# Success payload of `MetadataProvider.lookup` / `search`.
struct MetadataRecords {
  # Records in the provider's relevance order; empty when nothing matched.
  records @0 :List(MetadataRecord);
}

# Result union of `MetadataProvider.lookup` / `search`.
struct MetadataRecordsReply {
  union {
    # Success: matching records.
    ok @0 :MetadataRecords;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One chapter in a provider's chapter layout. Chapters are listed in
# pre-order: a chapter with `depth` n + 1 is nested under the nearest
# earlier chapter with `depth` n.
struct MetadataChapter {
  # Chapter title.
  title @0 :Text;
  # Start offset in milliseconds from the beginning of the title.
  startMs @1 :UInt64;
  # Length in milliseconds when known.
  lengthMs @2 :UInt64 $optional;
  # Nesting depth; 0 for a top-level chapter.
  depth @3 :UInt32;
}

# Success payload of `MetadataProvider.chapters`.
struct MetadataChapters {
  # False when the provider has no chapter layout for the edition.
  found @0 :Bool;
  # Chapters in pre-order; empty when not `found`.
  chapters @1 :List(MetadataChapter);
  # Length of the store's spoken brand intro in milliseconds when known.
  brandIntroMs @2 :UInt64 $optional;
  # Length of the store's spoken brand outro in milliseconds when known.
  brandOutroMs @3 :UInt64 $optional;
  # Total runtime the layout was measured against, in milliseconds.
  runtimeMs @4 :UInt64 $optional;
  # Whether the provider marks the offsets as exact rather than estimated.
  accurate @5 :Bool;
}

# Result union of `MetadataProvider.chapters`.
struct MetadataChaptersReply {
  union {
    # Success: chapter layout or not-found marker.
    ok @0 :MetadataChapters;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `MetadataProvider.editions`.
struct MetadataEditionsParams {
  # Identifiers to place, at most `maxMetadataEditionIds`; never empty. A
  # provider answers the schemes it serves (ISBN for Open Library) and
  # leaves the rest out of its reply.
  identifiers @0 :List(Identifier);
  # Carriers the host wants listed in `MetadataEditionGroup.editions`; empty
  # means every carrier.
  mediaKinds @1 :List(MediaKind);
  # The account this provider looks up as, for a provider whose manifest
  # declares `[metadata] account = "lookup"`: the sealed credential of the
  # account its `type = "account"` setting names. Empty (`accountId` "")
  # for every other provider and when no account is chosen; never log it.
  credential @2 :AccountCredential;
}

# What a provider knows about the work one asked identifier belongs to.
struct MetadataEditionGroup {
  # The asked identifier this group answers, as the host sent it.
  identifier @0 :Identifier;
  # Identifiers naming the work (an Open Library or catalog work id); empty when the
  # provider knows the identifier but not its work. At most
  # `maxMetadataGroupIdentifiers`.
  workIdentifiers @1 :List(Identifier);
  # Editions of that work in a wanted carrier, each with its `mediaKind`
  # set and its own identifiers; at most `maxMetadataGroupEditions`. The
  # asked edition itself may be among them.
  editions @2 :List(MetadataRecord);
  # Identifiers of the work's other editions whose carrier the provider does
  # not know; the host may ask storefronts about them. At most
  # `maxMetadataGroupIdentifiers`.
  otherIdentifiers @3 :List(Identifier);
}

# Success payload of `MetadataProvider.editions`.
struct MetadataEditions {
  # One group per asked identifier the provider could place, in any order;
  # an identifier it knows nothing about has no group.
  groups @0 :List(MetadataEditionGroup);
}

# Result union of `MetadataProvider.editions`.
struct MetadataEditionsReply {
  union {
    # Success: the groups the provider could place.
    ok @0 :MetadataEditions;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `MetadataProvider.passages`.
struct MetadataPassagesParams {
  # Identifiers of one work: its editions' ISBNs and store ids and the
  # work's own ids (an Open Library work id); at most `maxPassageIds`, never
  # empty. A provider uses the schemes it can resolve and ignores the rest.
  identifiers @0 :List(Identifier);
  # Language tags the library reads (`en`, `de`), most preferred first; at
  # most `maxPassageLanguages`. Empty means any language.
  languages @1 :List(Text);
}

# What a passage tells about its work.
enum PassageKind {
  # Not set; the host refuses the passage.
  unspecified @0;
  # A summary of what happens in the work: an article's plot or synopsis
  # section.
  plot @1;
}

# One passage of free-licensed text about a work, with what its licence
# needs to credit it.
struct MetadataPassage {
  # What the passage tells; `unspecified` is refused.
  kind @0 :PassageKind;
  # Language tag of the text; one of the asked languages when any were
  # asked.
  language @1 :Text;
  # Plain text without markup, 1 to `maxPassageBytes` bytes.
  text @2 :Text;
  # `https://` address of the page the text comes from, at most
  # `maxPassageFieldBytes` bytes.
  sourceUrl @3 :Text;
  # The source's id of the page version the text was read from, 1 to
  # `maxPassageFieldBytes` bytes; another value means the text changed.
  revision @4 :Text;
  # SPDX identifier of the text's licence, such as `CC-BY-SA-4.0`.
  licence @5 :Text;
  # Title of the source page, for the credit line; at most
  # `maxPassageFieldBytes` bytes.
  title @6 :Text;
}

# Success payload of `MetadataProvider.passages`.
struct MetadataPassages {
  # Passages about the work, at most `maxPassages`, best first; empty when
  # the provider found none.
  passages @0 :List(MetadataPassage);
}

# Result union of `MetadataProvider.passages`.
struct MetadataPassagesReply {
  union {
    # Success: the passages found.
    ok @0 :MetadataPassages;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One id a store or catalog gives a person.
struct PersonId {
  # Key of the plugin that issued the id (`audible`), as the host records it;
  # a provider uses the issuers it knows and ignores the rest.
  source @0 :Text;
  # The id as the issuer prints it (an Audible author ASIN); never empty.
  value @1 :Text;
  # Marketplace the id is scoped to; absent for global ids.
  marketplace @2 :Text $optional;
}

# Params of `MetadataProvider.person`.
struct MetadataPersonParams {
  # The person's name as the library shows it, 1 to `maxPersonFieldBytes`
  # bytes.
  name @0 :Text;
  # What the person does in the library (`author`, `narrator`, or both);
  # never empty.
  roles @1 :List(CreditRole);
  # Ids stores and catalogs give the person, at most `maxPersonIds`; empty
  # when none is known.
  ids @2 :List(PersonId);
  # Identifiers of works credited to the person and of their editions, at
  # most `maxPersonWorkIds`. A provider may follow a work to its author or
  # narrator and accept the one whose name this is.
  workIdentifiers @3 :List(Identifier);
  # Language tags the library reads, most preferred first, at most
  # `maxPersonLanguages`. Empty means any language.
  languages @4 :List(Text);
}

# One biography of a person, with what its credit line needs.
struct PersonBiography {
  # Language tag of the text; one of the asked languages when any were
  # asked.
  language @0 :Text;
  # Plain text without markup, 1 to `maxBiographyBytes` bytes; a blank line
  # separates paragraphs.
  text @1 :Text;
  # Name of the source, as a reader knows it (`Wikipedia`); 1 to
  # `maxPersonLabelBytes` bytes.
  sourceName @2 :Text;
  # `https://` address of the page the text comes from; absent when the
  # source has no page for the person.
  sourceUrl @3 :Text $optional;
  # The source's id of the page version the text was read from; absent when
  # the source keeps none.
  revision @4 :Text $optional;
  # SPDX identifier of the text's licence, such as `CC-BY-SA-4.0`; absent
  # when the source states none.
  licence @5 :Text $optional;
}

# One picture of a person, with what its credit line needs.
struct PersonPicture {
  # `https://` address of the image; the host downloads and re-encodes it.
  imageUrl @0 :Text;
  # Name of the source, as a reader knows it (`Wikimedia Commons`); 1 to
  # `maxPersonLabelBytes` bytes.
  sourceName @1 :Text;
  # `https://` address of the page that describes the image; absent when
  # there is none.
  sourceUrl @2 :Text $optional;
  # Who made the image, as plain text; absent when the source does not say.
  credit @3 :Text $optional;
  # The image's licence as a reader knows it (`CC BY-SA 4.0`, `Public
  # domain`), at most `maxPersonLabelBytes` bytes; absent when the source
  # states none.
  licence @4 :Text $optional;
}

# Success payload of `MetadataProvider.person`.
struct MetadataPerson {
  # Biographies, at most `maxPersonEntries`, best first; empty when the
  # provider found none.
  biographies @0 :List(PersonBiography);
  # Pictures, at most `maxPersonEntries`, best first; empty when the
  # provider found none.
  pictures @1 :List(PersonPicture);
}

# Result union of `MetadataProvider.person`.
struct MetadataPersonReply {
  union {
    # Success: what the provider found.
    ok @0 :MetadataPerson;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `MediaDownloader.downloadMedia`.
struct MediaDownloadParams {
  # Absolute `https://` URLs to fetch, at most `maxDownloadUrls`; never empty.
  # The host has already checked each one against its URL policy.
  urls @0 :List(Text);
  # Largest body, in bytes, the host accepts for one URL; at most
  # `maxImageBytes` for images and `maxAudioBytes` for audio. The sink refuses a larger body, which fails that URL
  # only.
  maxBytes @1 :UInt32;
  # Conditional request headers per URL, in the same order as `urls`, from
  # the host's cached copy. Empty, or shorter than `urls`, means the
  # remaining URLs are fetched unconditionally.
  conditions @2 :List(DownloadCondition);
  # What the URLs name: cover art (the default) or a storefront's audio
  # sample (`CatalogHit.sampleUrl`). A fetcher sends a matching `Accept`
  # header and refuses a body whose `Content-Type` names something else;
  # the host checks and re-encodes either kind regardless.
  media @3 :RemoteMedia;
  # First byte to fetch of each body, when `rangeLength` is not zero.
  rangeStart @4 :UInt64;
  # How many bytes to fetch of each body from `rangeStart` on; `0` (the
  # default) fetches whole bodies. At most `maxBytes`. A fetcher sends a
  # `Range` header and stores only a `206` for exactly these bytes, with
  # `DownloadResult.completeLength`; it stores nothing when the server
  # answers with the whole body. The host then does without the range.
  rangeLength @5 :UInt32;
}

# The kind of public media `MediaDownloader.downloadMedia` downloads.
enum RemoteMedia {
  # Cover art or another image.
  image @0;
  # A short audio sample of a book.
  audio @1;
}

# Validators the host already holds for one URL, sent as conditional request
# headers so an unchanged image costs a `304` instead of its body.
struct DownloadCondition {
  # `If-None-Match` value: the `ETag` the host stored, verbatim; empty for
  # none.
  ifNoneMatch @0 :Text $optional;
  # `If-Modified-Since` value: the `Last-Modified` the host stored,
  # verbatim; empty for none.
  ifModifiedSince @1 :Text $optional;
}

# What happened to one requested URL.
struct DownloadResult {
  # The requested URL, verbatim.
  url @0 :Text;
  # Whether the body was put into the sink under this URL's index.
  stored @1 :Bool;
  # `Content-Type` the server sent. Advisory: the host sniffs the bytes.
  contentType @2 :Text $optional;
  # Why nothing was stored (HTTP status, size cap, timeout, refused host).
  error @3 :Text $optional;
  # The server answered `304 Not Modified` to the URL's conditions: nothing
  # was put into the sink and the host's copy is still current.
  notModified @4 :Bool;
  # `ETag` the server sent, verbatim. Advisory: the host parses and caps it.
  etag @5 :Text $optional;
  # `Last-Modified` the server sent, verbatim.
  lastModified @6 :Text $optional;
  # `Cache-Control` the server sent, verbatim (several lines joined with
  # `, `).
  cacheControl @7 :Text $optional;
  # `Expires` the server sent, verbatim.
  expires @8 :Text $optional;
  # `Date` the server sent, verbatim.
  date @9 :Text $optional;
  # `Age` the server (or a cache in front of it) sent, verbatim.
  age @10 :Text $optional;
  # HTTP status of the final response when the server answered but nothing
  # was stored because of that answer (for example `404` for an image that
  # does not exist). Absent when something else stopped the download (a
  # timeout, a refused host, the size cap) or a body was stored. The host
  # answers its own clients `404` for a `404` or `410` here instead of a
  # gateway failure.
  status @11 :UInt16 $optional;
  # Length of the complete body in bytes, from the `Content-Range` of a
  # stored range (`MediaDownloadParams.rangeLength`); absent for a whole
  # body. The host refuses a range of a body of another length than the one
  # it is reading.
  completeLength @12 :UInt64 $optional;
}

# Success payload of `MediaDownloader.downloadMedia`.
struct DownloadResults {
  # One entry per requested URL, in request order.
  downloads @0 :List(DownloadResult);
}

# Result union of `MediaDownloader.downloadMedia`.
struct DownloadResultsReply {
  union {
    # Success: one entry per requested URL.
    ok @0 :DownloadResults;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# A field of a `MetadataFileRecord`. Dialects declare in the manifest which
# fields their format carries; a parsed record lists the ones its file
# states, and a render request lists the ones to write.
enum MetadataField {
  # `MetadataFileRecord.title`.
  title @0;
  # `MetadataFileRecord.subtitle`.
  subtitle @1;
  # `MetadataFileRecord.description`.
  description @2;
  # `MetadataFileRecord.publisher`.
  publisher @3;
  # `MetadataFileRecord.publishedAt`.
  publishedAt @4;
  # `MetadataFileRecord.language`.
  language @5;
  # `MetadataFileRecord.genres`.
  genres @6;
  # `MetadataFileRecord.tags`.
  tags @7;
  # `MetadataFileRecord.abridgement`.
  abridgement @8;
  # `MetadataFileRecord.expressionKind`.
  expressionKind @9;
  # `MetadataFileRecord.identifiers`.
  identifiers @10;
  # `MetadataFileRecord.credits` in the roles `creditRoles` names.
  credits @11;
  # `MetadataFileRecord.seriesEntries`.
  series @12;
  # `MetadataFileRecord.chapters`.
  chapters @13;
  # `MetadataFileRecord.durationMs`.
  duration @14;
  # `MetadataFileRecord.explicitness`.
  explicitness @15;
}

# What one metadata file says about the edition it sits beside. A field the
# file does not state is left out of `present` and means "unknown", never
# "cleared"; a field in `present` with an empty value means the file states
# that it is empty. The host checks every value against the `maxMetadataFile*`
# caps and refuses a record that states a field its dialect does not carry.
struct MetadataFileRecord {
  # Fields the file states, each at most once; at most the fields the
  # dialect declares.
  present @0 :List(MetadataField);
  # Primary title.
  title @1 :Text $optional;
  # Subtitle when distinct from `title`.
  subtitle @2 :Text $optional;
  # Long description / blurb; at most `maxMetadataFileDescriptionBytes`.
  description @3 :Text $optional;
  # Publisher name.
  publisher @4 :Text $optional;
  # Publication date as `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
  publishedAt @5 :Text $optional;
  # Content language as the file prints it (a code or a name).
  language @6 :Text $optional;
  # Genre labels in file order.
  genres @7 :List(Text);
  # Free tags in file order.
  tags @8 :List(Text);
  # Whether the edition is abridged; `unknown` when the file does not say.
  abridgement @9 :Abridgement;
  # How the work is realised; `unspecified` when the file does not say.
  expressionKind @10 :ExpressionKind;
  # External identifiers the file carries.
  identifiers @11 :List(Identifier);
  # Credited contributors in billing order, only in the roles `creditRoles`
  # names.
  credits @12 :List(Credit);
  # Credit roles the file states, each at most once. A role listed here
  # with no credit means the file states nobody in that role; a role left
  # out is unknown. Empty unless `present` holds `credits`.
  creditRoles @13 :List(CreditRole);
  # Series the work belongs to.
  seriesEntries @14 :List(SeriesEntry);
  # Chapter layout in pre-order (see `MetadataChapter`); at most
  # `maxMetadataFileChapters`, starts never decreasing.
  chapters @15 :List(MetadataChapter);
  # Running time in milliseconds.
  durationMs @16 :UInt64 $optional;
  # Whether the edition is explicit (adult) content; `unknown` when the
  # file does not say.
  explicitness @17 :Explicitness;
}

# Params of `MetadataFiles.parse`.
struct MetadataFileParseParams {
  # Dialect id from the manifest's `[[metadata_files.dialects]]` that the
  # host routed the file to.
  dialect @0 :Text;
  # The file's name without any folder (`metadata.json`, `Book.opf`).
  fileName @1 :Text;
  # The whole file; at most `maxMetadataFileBytes`.
  bytes @2 :Data;
}

# Success payload of `MetadataFiles.parse`.
struct MetadataFileParsed {
  # What the file says.
  record @0 :MetadataFileRecord;
}

# Result union of `MetadataFiles.parse`. A file the dialect cannot read is
# `invalid_params`, so the host records it as unreadable and moves on.
struct MetadataFileParseReply {
  union {
    # Success: the parsed record.
    ok @0 :MetadataFileParsed;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One audio file of the edition a sidecar describes, for formats that name
# their audio (a CUE sheet's `FILE` lines).
struct MetadataAudioFile {
  # The file's name without any folder, as it sits next to the sidecar.
  name @0 :Text;
  # Running time in milliseconds; 0 when the host does not know it.
  durationMs @1 :UInt64;
}

# Params of `MetadataFiles.render`.
struct MetadataFileRenderParams {
  # Dialect id from the manifest; one that declares `writes = true`.
  dialect @0 :Text;
  # Values to write. Only the fields in `fields` are read from it.
  record @1 :MetadataFileRecord;
  # Fields to set, each at most once and all declared by the dialect. A
  # listed field with an empty value removes it from the file.
  fields @2 :List(MetadataField);
  # The file as it is now; empty when the host is creating it. Everything
  # the dialect does not change (unknown keys, comments, other fields) is
  # kept. At most `maxMetadataFileBytes`.
  existing @3 :Data;
  # The edition's audio files in playback order, at most
  # `maxMetadataAudioFiles`; empty when the host has none or does not know
  # them. Chapter starts in `record` count from the start of the first file.
  audioFiles @4 :List(MetadataAudioFile);
}

# Success payload of `MetadataFiles.render`.
struct MetadataFileRendered {
  # The new file; at most `maxMetadataFileBytes`. Empty when the dialect has
  # nothing left to write; the host decides whether to remove the file.
  bytes @0 :Data;
}

# Result union of `MetadataFiles.render`.
struct MetadataFileRenderReply {
  union {
    # Success: the new file.
    ok @0 :MetadataFileRendered;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# How urgent a notification is. Routing rules carry a minimum severity.
enum NotificationSeverity {
  # Informational.
  info @0;
  # Needs attention soon.
  warning @1;
  # Needs attention now; ignores quiet hours for administrators.
  critical @2;
}

# Who a notification type is for. The account audience is reserved to the
# host; a plugin may declare only operational and patron types.
enum NotificationAudience {
  # Administrators and library channels.
  operational @0;
  # One patron, under their own preferences.
  patron @1;
  # Account mail and security notices; host-only.
  account @2;
}

# Lifecycle step of an alert, for services such as PagerDuty that open and
# close incidents.
enum NotificationAlertAction {
  # Not an alert: a one-off message.
  none @0;
  # Open (or update) the alert named by `alertKey`.
  trigger @1;
  # Close the alert named by `alertKey`.
  resolve @2;
}

# Kind of destination a `Notifier` sends to.
enum NotifyDestinationKind {
  # A library channel the instance itself is configured for (its settings
  # hold the webhook or service key); `addressJson` is empty.
  channel @0;
  # One patron's own address on this instance (`addressJson`).
  personal @1;
}

# One labelled value shown with a notification.
struct NotificationField {
  # Label; at most `maxNotificationTitleBytes`.
  name @0 :Text;
  # Value; at most `maxNotificationFieldBytes`.
  value @1 :Text;
}

# A message the host rendered for one notification. Every link is built
# from the library's public origin, never from a request.
struct NotificationMessage {
  # Host-assigned id, the same on every destination's copy; plugins use it
  # as an idempotency key where the service takes one.
  notificationId @0 :Text;
  # Notification type id (`job_failed`, `<plugin>:sync_failed`).
  notificationType @1 :Text;
  # How urgent it is.
  severity @2 :NotificationSeverity;
  # Short title; at most `maxNotificationTitleBytes`.
  title @3 :Text;
  # Plain-text body; at most `maxNotificationTextBytes`.
  text @4 :Text;
  # Markdown body for chat services; at most `maxNotificationTextBytes`.
  markdown @5 :Text $optional;
  # Minimal HTML body for email; at most `maxNotificationHtmlBytes`.
  html @6 :Text $optional;
  # Absolute `https` (or loopback `http`) link into the library.
  link @7 :Text $optional;
  # Labelled values, at most `maxNotificationFields`.
  fields @8 :List(NotificationField);
  # Messages with one group key may be threaded or collapsed together.
  groupKey @9 :Text $optional;
  # Alert lifecycle step; `none` for a one-off message.
  alertAction @10 :NotificationAlertAction;
  # Alert this message opens or closes; required unless `alertAction` is
  # `none`.
  alertKey @11 :Text $optional;
  # True when the body carries a secret (an account-mail link): the plugin
  # and SDKs must never log it.
  sensitive @12 :Bool;
  # The library's home page (`https://library.example.com/`), built from its
  # public origin like `link`; absent when no public origin is set. Email
  # footers link to it.
  libraryOrigin @13 :Text $optional;
  # One-click unsubscribe link (RFC 8058) for a patron notification sent to
  # one patron's personal address, built from the public origin like `link`:
  # a POST of `List-Unsubscribe=One-Click` to it turns this notification
  # type off at this address, and a GET shows a confirmation page. Absent
  # for channel destinations, account mail and when the public origin is
  # not set or not `https`. Email notifiers put it in `List-Unsubscribe`
  # with `List-Unsubscribe-Post` and link it from the footer. The URL is a
  # credential (its token turns the type off without signing in): the
  # plugin and SDKs must never log it, even when `sensitive` is false.
  unsubscribeUrl @14 :Text $optional;
}

# Where a `Notifier.send` goes.
struct NotifyDestination {
  # Channel or personal destination.
  kind @0 :NotifyDestinationKind;
  # Host id of the destination, stable across sends.
  destinationId @1 :Text;
  # Personal address as a JSON object of the fields the manifest's
  # `[[notifier.address_fields]]` declare; empty for a channel. At most
  # `maxNotifierAddressBytes`. May hold secrets; never logged.
  addressJson @2 :Text;
}

# Logo of a `MessageTheme`: a lockup drawn in place of the Bookclerk mark and
# name at the top of a message.
struct MessageThemeLogo {
  # The PNG, at most `maxMessageThemeLogoBytes`; empty when the theme has no
  # logo. The host checked that it is one still image of `width` by `height`
  # pixels. Send it inside the message; there is no URL to link to.
  png @0 :Data;
  # Width in pixels, at most 1024.
  width @1 :UInt16;
  # Height in pixels, 30 to 1024.
  height @2 :UInt16;
  # What the logo says, for readers that do not show it.
  alt @3 :Text;
}

# How the library's administrator wants messages to look: values the host
# read from the library's theme and checked, for a notifier that lays its
# messages out. It is the same for every recipient and says nothing about
# them.
#
# Colours are `#rrggbb` in lower case. Font stacks are CSS `font-family`
# lists that end in a generic family; no font is fetched for them.
struct MessageTheme {
  # SHA-256 of the frozen theme, in lower-case hex. Empty when the host gives
  # no theme: every other value is then unset, and the notifier uses its own
  # look.
  revision @0 :Text;
  # The theme's name.
  name @1 :Text;
  # Behind everything.
  page @2 :Text;
  # Behind the message.
  card @3 :Text;
  # Behind an introduction or aside.
  panel @4 :Text;
  # Body text and headings.
  text @5 :Text;
  # Secondary text and the footer.
  mutedText @6 :Text;
  # The rule across the card's top.
  accent @7 :Text;
  # Hairlines between fields.
  line @8 :Text;
  # The button's fill.
  buttonBackground @9 :Text;
  # The button's label.
  buttonText @10 :Text;
  # Font stack of headings.
  headingFont @11 :Text;
  # Font stack of everything else.
  bodyFont @12 :Text;
  # Corner radius of cards and buttons, in pixels.
  cornerRadiusPx @13 :UInt16;
  # Logo, when the theme has one.
  logo @14 :MessageThemeLogo;
}

# Params of `Notifier.send`.
struct NotifySendParams {
  # What to send.
  message @0 :NotificationMessage;
  # Where to send it.
  destination @1 :NotifyDestination;
  # Recipient keys this attempt is for: the ones an earlier `NotifySent`
  # said were deferred or left unanswered. Empty sends to every recipient.
  # A plugin that never answers recipients never gets any.
  recipients @2 :List(Text);
  # How the library's messages look.
  theme @3 :MessageTheme;
}

# How far a message, or one recipient's copy, got when `send` returned.
enum NotifySendState {
  # The service or relay took responsibility for it. Whether it arrives is
  # not known yet; this is all SMTP can say.
  accepted @0;
  # The recipient's service itself has it (a chat post, a webhook receiver's
  # `2xx`).
  delivered @1;
  # Everything was handed over but no answer came back, so it may or may not
  # have been accepted. The host sends an operational or account message
  # once more and a patron's not at all.
  ambiguous @2;
  # Not taken now; the host retries this recipient. Only in a
  # `NotifyRecipientResult`: a whole send that must wait answers an error.
  deferred @3;
  # Refused for good. Only in a `NotifyRecipientResult`.
  rejected @4;
}

# What happened to one recipient of a message with several.
struct NotifyRecipientResult {
  # The plugin's own stable key for the recipient, at most
  # `maxNotifyRecipientKeyBytes` of printable ASCII without spaces. Never the
  # address itself: it is stored in the delivery log.
  recipient @0 :Text;
  # Masked name for administrators (`a***@example.com`); at most
  # `maxNotificationTitleBytes`.
  label @1 :Text;
  # How far this recipient's copy got.
  state @2 :NotifySendState;
  # Short machine code of the answer (`550 5.1.1`), at most
  # `maxNotifyCodeBytes` of letters, digits, spaces, `.`, `_` and `-`; never
  # the service's own text.
  code @3 :Text $optional;
}

# Success payload of `Notifier.send`.
struct NotifySent {
  # The service's id for the message, when it gives one. Delivery reports
  # name the message by it or by `messageId`.
  providerId @0 :Text $optional;
  # Where the message landed, as `service:kind:id`
  # (`discord:channel:1234`), when the service says. The library keeps it so
  # another plugin that posts there can tell what is already there. Never a
  # secret, and never the address the message was sent through.
  place @1 :Text $optional;
  # How far the message got. Ignored when `recipients` is not empty.
  # `deferred` and `rejected` are not valid here.
  state @2 :NotifySendState;
  # The id the plugin itself gave the message (an email's `Message-ID`), the
  # same on every attempt with one `notificationId`. It correlates copies and
  # reports; it does not stop a service from delivering twice.
  messageId @3 :Text $optional;
  # One entry per recipient tried, at most `maxNotifyRecipients`; empty when
  # the destination is a single recipient the plugin does not name.
  recipients @4 :List(NotifyRecipientResult);
}

# What a service reported about a message after it was accepted.
enum NotifyReportKind {
  # It reached the recipient's service.
  delivered @0;
  # Still trying, or a temporary bounce.
  delayed @1;
  # It was returned for good: the address does not take mail.
  bounced @2;
  # The recipient marked it as spam.
  complaint @3;
}

# One report about one message.
struct NotifyDeliveryReport {
  # The service's id for this report, at most `maxNotificationFieldBytes`;
  # the host applies each id once per instance.
  eventId @0 :Text;
  # What happened.
  kind @1 :NotifyReportKind;
  # The `providerId` or `messageId` the send answered.
  message @2 :Text;
  # The recipient key it is about; absent for the whole message.
  recipient @3 :Text $optional;
  # Short machine code, as `NotifyRecipientResult.code`.
  code @4 :Text $optional;
  # When the service says it happened, in Unix milliseconds; zero when it
  # does not say. The host never stores a time in the future.
  occurredAtMs @5 :UInt64;
}

# Params of `NotificationRaiser.report`.
struct NotifyReportParams {
  # 1 to `maxNotifyReports` reports.
  reports @0 :List(NotifyDeliveryReport);
}

# Success payload of `NotificationRaiser.report`.
struct NotifyReported {
  # Reports that changed the delivery log.
  recorded @0 :UInt32;
  # Reports that changed nothing: repeats, or older news than the log has.
  ignored @1 :UInt32;
  # `eventId`s that name no message this instance sent. A report can outrun
  # the `send` it is about, so offer these again later (leave the webhook
  # delivery unacknowledged) before giving up.
  unmatched @2 :List(Text);
}

# Result union of `NotificationRaiser.report`.
struct NotifyReportReply {
  union {
    # The reports were read.
    ok @0 :NotifyReported;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `Notifier.send`.
struct NotifySendReply {
  union {
    # Delivered.
    ok @0 :NotifySent;
    # Typed failure; `rate_limited`, `unavailable`, `deadline_exceeded` and `cancelled` are retried.
    err @1 :PluginError;
  }
}

# Params of `Notifier.validateDestination`.
struct NotifyValidateParams {
  # Address document as the patron entered it; at most
  # `maxNotifierAddressBytes`.
  addressJson @0 :Text;
}

# Success payload of `Notifier.validateDestination`.
struct NotifyValidated {
  # Normalised address document the host saves; at most
  # `maxNotifierAddressBytes`.
  addressJson @0 :Text;
  # Short label shown to the patron (`a***@example.com`); never a secret.
  label @1 :Text $optional;
}

# Result union of `Notifier.validateDestination`. An address the plugin
# refuses is `invalid_params`.
struct NotifyValidateReply {
  union {
    # Accepted, normalised address.
    ok @0 :NotifyValidated;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Notifier.checkDeliverability`.
struct NotifyDeliverabilityParams {
  # The host's `test` notification, rendered as a real one is, so the
  # checkers score the plugin's real output.
  message @0 :NotificationMessage;
  # How the library's messages look, as `Notifier.send` gets it.
  theme @1 :MessageTheme;
}

# How one deliverability check or piece of advice came out.
enum NotifyCheckOutcome {
  # Passed; nothing to change.
  passed @0;
  # Works, but could be better.
  warning @1;
  # Likely to land in spam or be refused; fix it first.
  failed @2;
  # Not run: not set up, not approved, or the service did not answer.
  skipped @3;
}

# One checker's result.
struct NotifyDeliverabilityCheck {
  # Service name (`Postmark spam check`); at most `maxNotificationTitleBytes`.
  service @0 :Text;
  # How it came out.
  outcome @1 :NotifyCheckOutcome;
  # One-line result (`SpamAssassin score 0.8; under 5 passes`); at most
  # `maxNotificationFieldBytes`.
  summary @2 :Text;
  # Absolute `https` link to the service's full report, when it has one.
  reportUrl @3 :Text $optional;
}

# One thing the operator can do, merged from every check.
struct NotifyDeliverabilityAdvice {
  # `failed` is a fix, `warning` an improvement, `passed` what is already
  # right; never `skipped`.
  outcome @0 :NotifyCheckOutcome;
  # Short heading; at most `maxNotificationTitleBytes`.
  title @1 :Text;
  # What to change and where; at most `maxNotificationFieldBytes`.
  detail @2 :Text;
  # The `service` names of the checks that raised it.
  sources @3 :List(Text);
}

# Success payload of `Notifier.checkDeliverability`.
struct NotifyDeliverabilityReport {
  # One entry per checker, at most `maxDeliverabilityChecks`.
  checks @0 :List(NotifyDeliverabilityCheck);
  # Merged advice, most urgent first; at most `maxDeliverabilityAdvice`.
  advice @1 :List(NotifyDeliverabilityAdvice);
}

# Result union of `Notifier.checkDeliverability`.
struct NotifyDeliverabilityReply {
  union {
    # The report.
    ok @0 :NotifyDeliverabilityReport;
    # Typed failure; `unsupported` when the plugin has no check.
    err @1 :PluginError;
  }
}

# Params of `NotificationRaiser.raise`.
struct NotifyRaiseParams {
  # Type id from the plugin's `[[notifications.types]]` (without the plugin
  # prefix the host adds).
  notificationType @0 :Text;
  # Labelled values, at most `maxNotificationFields`.
  fields @1 :List(NotificationField);
  # Patron the notification is for; required for a patron-audience type
  # and must be inside the invocation's account scope; empty otherwise.
  patronId @2 :Text $optional;
  # Path inside the library the notification links to (starts with `/`);
  # the host prefixes the public origin.
  linkPath @3 :Text $optional;
  # Messages with one group key may be threaded or collapsed together.
  groupKey @4 :Text $optional;
  # Alert lifecycle step; `none` for a one-off notification.
  alertAction @5 :NotificationAlertAction;
  # Alert this raise opens or closes; required unless `alertAction` is
  # `none`.
  alertKey @6 :Text $optional;
}

# Success payload of `NotificationRaiser.raise`.
struct NotifyRaised {
  # Host-assigned notification id.
  notificationId @0 :Text;
}

# Result union of `NotificationRaiser.raise`.
struct NotifyRaiseReply {
  union {
    # Accepted by the router.
    ok @0 :NotifyRaised;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One data point, shaped like Workers Analytics Engine's
# `writeDataPoint({ blobs, doubles, indexes })`.
struct DataPoint {
  # Dimensions, `blob1` onwards; at most `maxDataPointBlobs`, together at
  # most `maxDataPointBlobBytes`.
  blobs @0 :List(DataPointValue);
  # Numeric values, `double1` onwards; at most `maxDataPointDoubles`, each
  # finite.
  doubles @1 :List(Float64);
  # The sampling key; at most `maxDataPointIndexes`, at most
  # `maxDataPointIndexBytes`.
  indexes @2 :List(DataPointValue);
}

# One blob or index of a `DataPoint`.
struct DataPointValue {
  union {
    # No value (JavaScript `null`).
    null @0 :Void;
    # A UTF-8 string.
    text @1 :Text;
    # Bytes (JavaScript `ArrayBuffer`).
    bytes @2 :Data;
  }
}

# Success payload of `MetricsDataset.writeDataPoints`.
struct DataPointsWritten {
  # Points accepted: kept, sampled out, or dropped because metrics are off.
  accepted @0 :UInt32;
}

# Result union of `MetricsDataset.writeDataPoints`.
struct WriteDataPointsReply {
  union {
    # The points were accepted.
    ok @0 :DataPointsWritten;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# What a model does. A model has exactly one task, and the task fixes the
# shape of `AiRunParams.input` and of the reply.
enum AiTask {
  # Turns each text into one vector; similar texts get nearby vectors.
  textEmbeddings @0;
  # Writes down the words spoken in a stretch of audio.
  speechToText @1;
}

# What a text is to an embedding model. Some models embed a search query
# differently from the documents it is matched against.
enum AiTextRole {
  # Stored content: a description, a passage.
  document @0;
  # A search query matched against documents.
  query @1;
}

# One model an `ai` plugin serves.
struct AiModel {
  # Model id within the plugin (`bekko-a8m`): lowercase letters, digits,
  # `.`, `_` and `-`. Callers name it `@<plugin id>/<model id>`; the whole
  # name is at most `maxAiModelNameBytes`.
  modelId @0 :Text;
  # The model's one task.
  task @1 :AiTask;
  # Digest of everything that decides the output: weights, tokenizer and
  # the language packs loaded. Outputs are comparable only when it matches.
  revision @2 :Text;
  # Text embeddings: numbers per vector, at most `maxAiEmbedDimensions`.
  dimensions @3 :UInt32 $optional;
  # Text embeddings: tokens read from one text; the rest is cut off.
  maxTokens @4 :UInt32 $optional;
  # BCP 47 tags of the languages the model is loaded for, at most
  # `maxAiLanguages`; empty when it has no language packs. For speech to
  # text, the languages the model transcribes; empty when it does not say.
  languages @5 :List(Text);
  # Speech to text: longest audio one run takes, in milliseconds, at most
  # the length `maxAiSpeechAudioBytes` holds. A caller cuts longer audio
  # into pieces.
  maxAudioMs @6 :UInt32 $optional;
  # Speech to text: whether a reply carries `AiSpeechToTextOutput.words`.
  wordTimes @7 :Bool;
}

# Success payload of `AiModels.models`.
struct AiModelList {
  # Served models, at most `maxAiModels`, each `modelId` once.
  models @0 :List(AiModel);
}

# Result union of `AiModels.models`.
struct AiModelsReply {
  union {
    # The served models.
    ok @0 :AiModelList;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One text to embed.
struct AiEmbedText {
  # The text, at most `maxAiEmbedTextBytes`; never empty.
  text @0 :Text;
  # Document or query.
  role @1 :AiTextRole;
}

# Input of the `textEmbeddings` task.
struct AiTextEmbeddingsInput {
  # Texts to embed, 1 to `maxAiEmbedTexts`.
  texts @0 :List(AiEmbedText);
}

# Output of the `textEmbeddings` task.
struct AiTextEmbeddingsOutput {
  # Numbers per vector; equals the model's `AiModel.dimensions`.
  dimensions @0 :UInt32;
  # One vector per input text, in input order: `dimensions` little-endian
  # IEEE 754 32-bit floats each, concatenated. Every number is finite.
  vectors @1 :Data;
  # `AiModel.revision` of the model that made the vectors.
  revision @2 :Text;
  # Indexes (into the input texts, ascending, each once) of the texts
  # where the tokenizer met text outside the loaded language packs and
  # fell back to smaller pieces; such a vector should be recomputed after
  # the missing pack is added.
  fallbacks @3 :List(UInt32);
}

# Input of the `speechToText` task: one stretch of audio.
struct AiSpeechToTextInput {
  # The audio: one channel of signed 16-bit little-endian samples at
  # `aiSpeechSampleRateHz`. At least one sample, a whole number of
  # samples, at most `maxAiSpeechAudioBytes` and no longer than the
  # model's `AiModel.maxAudioMs`.
  audio @0 :Data;
  # BCP 47 tag of the language spoken, when the caller knows it. Empty
  # lets the model decide. A model may ignore it.
  language @1 :Text $optional;
  # Names and unusual words likely to be spoken (an author, a character),
  # to help the model spell them. At most `maxAiSpeechHints`, each 1 to
  # `maxAiSpeechHintBytes` bytes with no control character. A model may
  # ignore them.
  hints @2 :List(Text);
}

# One word of an `AiSpeechToTextOutput`, with when it was spoken.
struct AiSpeechWord {
  # The word as written, with any punctuation attached to it: 1 to
  # `maxAiSpeechWordBytes` bytes, no control character.
  text @0 :Text;
  # When the word starts, in milliseconds from the start of the audio.
  startMs @1 :UInt32;
  # When the word ends, in milliseconds from the start of the audio; not
  # before `startMs` and not after the end of the audio.
  endMs @2 :UInt32;
}

# Output of the `speechToText` task.
struct AiSpeechToTextOutput {
  # What was said, as one line: at most `maxAiSpeechTextBytes` bytes, no
  # control character. Empty when the audio holds no speech.
  text @0 :Text;
  # The words of `text` in spoken order, at most `maxAiSpeechWords`, with
  # start times that never go back. Empty when the model's
  # `AiModel.wordTimes` is false.
  words @1 :List(AiSpeechWord);
  # BCP 47 tag of the language the model wrote; empty when it does not
  # say.
  language @2 :Text $optional;
  # `AiModel.revision` of the model that wrote the text.
  revision @3 :Text;
  # How sure the model is of the text, 1 (a guess) to 100 (certain); absent
  # when the model gives no figure.
  confidence @4 :UInt32 $optional;
}

# Input to one model run: one field per `AiTask`, and exactly one is set
# (the others are null). A new task appends a field.
struct AiInput {
  # `textEmbeddings` task.
  textEmbeddings @0 :AiTextEmbeddingsInput;
  # `speechToText` task.
  speechToText @1 :AiSpeechToTextInput;
}

# Output of one model run: one field per `AiTask`, and exactly one is set
# (the others are null). A new task appends a field.
struct AiOutput {
  # `textEmbeddings` task.
  textEmbeddings @0 :AiTextEmbeddingsOutput;
  # `speechToText` task.
  speechToText @1 :AiSpeechToTextOutput;
}

# Params of `AiModels.run` and `AiRunner.run`.
struct AiRunParams {
  # On `AiModels.run`, the plugin's own `AiModel.modelId`. On
  # `AiRunner.run`, `@<plugin id>/<model id>` or a task alias
  # (`@library/text-embeddings`: the model the library chose for the task).
  model @0 :Text;
  # The input; the field set must match the model's task.
  input @1 :AiInput;
}

# Success payload of a model run.
struct AiRunOk {
  # The output; the field set matches the model's task.
  output @0 :AiOutput;
  # Full name of the model that ran (`@<plugin id>/<model id>`), so a
  # caller that used a task alias knows what answered. Set by the host on
  # `AiRunner.run`; empty on `AiModels.run`.
  model @1 :Text $optional;
}

# Result union of `AiModels.run` and `AiRunner.run`. A model the plugin
# does not serve is `not_found`; an input for another task is
# `invalid_params`; a caller without the grant gets `forbidden`.
struct AiRunReply {
  union {
    # The model ran.
    ok @0 :AiRunOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# What an `ACTIVITY` entry or change is about. Each kind belongs to one
# consent scope.
enum ActivityKind {
  # A wish for a book (`activity.wishlist`).
  wish @0;
  # A followed series or person (`activity.follows`).
  follow @1;
  # How far a patron is in an edition (`activity.progress`).
  progress @2;
  # The shelf a book is on, and whether it is finished (`activity.progress`).
  readingStatus @3;
  # A patron's ratings of a book (`activity.ratings`).
  rating @4;
  # That a patron reviewed a book (`activity.reviews`).
  review @5;
}

# What a follow follows.
enum ActivityFollowKind {
  # A series.
  series @0;
  # A person, for everything they write, host or read.
  person @1;
}

# Names one book. Exactly one of `workId`, `editionId`, `productId`, `asin` and
# `isbn` is set; a title never names a book, as two books can share one.
struct BookRef {
  # The library's work id, as events carry it.
  workId @0 :Text $optional;
  # The library's edition id, as events carry it.
  editionId @1 :Text $optional;
  # A store's product id.
  productId @2 :Text $optional;
  # With `productId`: plugin key of the store it belongs to
  # (`platform:bookclerk/source-chirp`); absent means the calling plugin.
  pluginKey @3 :Text $optional;
  # Audible ASIN of an edition.
  asin @4 :Text $optional;
  # ISBN-10 or ISBN-13 of an edition. One that sits on several works names
  # none of them.
  isbn @5 :Text $optional;
}

# Wishes for a book. The one change that may name a book the library does not
# know: by `asin`, `isbn` or `productId`, which the host then looks up in the
# stores.
struct WishAdd {
  # The book.
  book @0 :BookRef;
  # Title to show until the stores answer, at most `maxWishTextBytes`; ignored
  # for a book the library knows. Stores are asked by the book's ids only.
  title @1 :Text $optional;
  # Authors to show until the stores answer, at most `maxWishTextBytes`;
  # ignored for a book the library knows.
  authors @2 :Text $optional;
}

# One followed series or person.
struct ActivityFollowRef {
  # Whether it is a series or a person.
  kind @0 :ActivityFollowKind;
  # The library's series or person id, as events carry it.
  id @1 :Text;
}

# Sets how far a patron is in an edition.
struct PositionSet {
  # The book. An edition is the clearest name; for a work, the host takes the
  # edition the patron last played, or else its first.
  book @0 :BookRef;
  # Milliseconds from the start of the library's copy.
  positionMs @1 :UInt64;
  # When the patron got there; 0 or a time in the future means now.
  changedAtUnixMs @2 :UInt64 $optional;
}

# Marks a book finished, or not finished again.
struct FinishedSet {
  # The book.
  book @0 :BookRef;
  # Whether the patron finished it.
  finished @1 :Bool;
  # When that changed; 0 or a time in the future means now.
  changedAtUnixMs @2 :UInt64 $optional;
}

# Puts a book on a shelf, or takes it off.
struct ReadingStatusSet {
  # The book.
  book @0 :BookRef;
  # The shelf; `none` takes the book off every shelf, and `unknown` is
  # refused. `read` also marks the book finished.
  status @1 :ReadingStatus;
  # The day the patron started, `YYYY-MM-DD`; absent keeps the one stored.
  startedOn @2 :Text $optional;
  # The day the patron finished, `YYYY-MM-DD`; absent keeps the one stored.
  finishedOn @3 :Text $optional;
  # When that changed; 0 or a time in the future means now.
  changedAtUnixMs @4 :UInt64 $optional;
}

# Rates a book in stars: 0.5 to 5 in half steps. A rating left out is kept; at
# least one is set.
struct RatingSet {
  # The book.
  book @0 :BookRef;
  # The book overall.
  overall @1 :Float64 $optional;
  # The narration.
  performance @2 :Float64 $optional;
  # The story.
  story @3 :Float64 $optional;
  # When the patron rated it; 0 or a time in the future means now.
  changedAtUnixMs @4 :UInt64 $optional;
}

# Writes a patron's review. It stays in the library: a plugin can never turn
# on "Also post on" for a store.
struct ReviewSet {
  # The book.
  book @0 :BookRef;
  # Headline, plain text, at most `maxReviewTitleBytes`.
  title @1 :Text $optional;
  # The review, plain text, at most `maxReviewTextBytes`.
  text @2 :Text;
  # When the patron wrote it; 0 or a time in the future means now.
  changedAtUnixMs @3 :UInt64 $optional;
}

# Removes a patron's ratings or review of a book.
struct ActivityRemove {
  # The book.
  book @0 :BookRef;
  # When it was removed; 0 or a time in the future means now.
  changedAtUnixMs @1 :UInt64 $optional;
}

# One change to what a patron does.
struct ActivityChange {
  union {
    # Wish for a book (`activity.wishlist:write`).
    addWish @0 :WishAdd;
    # Stop wishing for a book (`activity.wishlist:write`).
    removeWish @1 :BookRef;
    # Follow a series or a person (`activity.follows:write`).
    addFollow @2 :ActivityFollowRef;
    # Stop following one (`activity.follows:write`).
    removeFollow @3 :ActivityFollowRef;
    # Set how far the patron is (`activity.progress:write`).
    setPosition @4 :PositionSet;
    # Mark a book finished or not (`activity.progress:write`).
    setFinished @5 :FinishedSet;
    # Put a book on a shelf (`activity.progress:write`).
    setReadingStatus @6 :ReadingStatusSet;
    # Rate a book (`activity.ratings:write`).
    setRating @7 :RatingSet;
    # Remove the ratings of a book (`activity.ratings:write`).
    removeRating @8 :ActivityRemove;
    # Write a review (`activity.reviews:write`).
    setReview @9 :ReviewSet;
    # Remove a review (`activity.reviews:write`).
    removeReview @10 :ActivityRemove;
  }
}

# Params of `Activity.change`.
struct ActivityEdit {
  # The patron to act for, as events and `Patrons` name them. A patron that is
  # disabled or does not exist is refused.
  patronId @0 :Text;
  # The change.
  change @1 :ActivityChange;
}

# What came of a change.
enum ActivityOutcome {
  # The library stored it and published its event.
  saved @0;
  # The library already held that value.
  unchanged @1;
  # The library holds a newer change, which stays.
  outdated @2;
}

# Success payload of `Activity.change`.
struct ActivityChanged {
  # What came of it.
  outcome @0 :ActivityOutcome;
}

# Result union of `Activity.change`. A book, series or person the library does
# not know, or the patron may not see, is `not_found`, as is an unknown
# patron; a disabled patron is `forbidden`.
struct ActivityChangeReply {
  union {
    # What came of the change.
    ok @0 :ActivityChanged;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Activity.list`.
struct ActivityQuery {
  # The kind of entry.
  kind @0 :ActivityKind;
  # Only this patron's entries. Needs the kind's `.identity` scope.
  patronId @1 :Text $optional;
  # Only entries about this work (`ActivityPage` entries carry the id); not
  # for follows.
  workId @2 :Text $optional;
  # `ActivityPage.cursor` of the page before; absent starts over.
  cursor @3 :Text $optional;
  # Most entries to return, at most `maxActivityPage`; 0 means that many.
  limit @4 :UInt32 $optional;
}

# An open wish.
struct WishEntry {
  # Who wishes; absent without `activity.wishlist.identity:read`, and for a
  # wish of the library's own.
  patronId @0 :Text $optional;
  # The library's work id.
  workId @1 :Text;
  # The edition wished for, when the wish names one.
  editionId @2 :Text $optional;
  # The book's title.
  title @3 :Text;
  # Its authors, comma-separated.
  authors @4 :Text $optional;
  # Its Audible ASIN.
  asin @5 :Text $optional;
  # Its ISBN.
  isbn @6 :Text $optional;
  # When the wish was made.
  createdAtUnixMs @7 :UInt64;
}

# A follow.
struct FollowEntry {
  # Who follows; absent without `activity.follows.identity:read`, and for a
  # follow of the library's own.
  patronId @0 :Text $optional;
  # What is followed.
  follow @1 :ActivityFollowRef;
  # Its name.
  name @2 :Text;
  # When the follow was made.
  createdAtUnixMs @3 :UInt64;
}

# How far a patron is in one edition.
struct ProgressEntry {
  # Who; absent without `activity.progress.identity:read`.
  patronId @0 :Text $optional;
  # The edition's work; absent only while the edition moves between works.
  workId @1 :Text $optional;
  # The edition.
  editionId @2 :Text;
  # Milliseconds from the start of the library's copy.
  positionMs @3 :UInt64;
  # The copy's length in milliseconds, when known.
  durationMs @4 :UInt64 $optional;
  # Whether they reached its end.
  finished @5 :Bool;
  # When it last changed.
  changedAtUnixMs @6 :UInt64;
}

# The shelf a book is on for a patron.
struct ReadingStatusEntry {
  # Who; absent without `activity.progress.identity:read`.
  patronId @0 :Text $optional;
  # The book.
  workId @1 :Text;
  # The shelf; `none` when it is on none.
  status @2 :ReadingStatus;
  # Whether they finished the book.
  finished @3 :Bool;
  # The day they started, `YYYY-MM-DD`.
  startedOn @4 :Text $optional;
  # The day they finished, `YYYY-MM-DD`.
  finishedOn @5 :Text $optional;
  # When any of these last changed.
  changedAtUnixMs @6 :UInt64;
}

# A patron's ratings of a book, in stars.
struct RatingEntry {
  # Who; absent without `activity.ratings.identity:read`.
  patronId @0 :Text $optional;
  # The book.
  workId @1 :Text;
  # The book overall.
  overall @2 :Float64 $optional;
  # The narration.
  performance @3 :Float64 $optional;
  # The story.
  story @4 :Float64 $optional;
  # When they last changed.
  changedAtUnixMs @5 :UInt64;
}

# That a patron reviewed a book. The words stay in the library.
struct ReviewEntry {
  # Who; absent without `activity.reviews.identity:read`.
  patronId @0 :Text $optional;
  # The book.
  workId @1 :Text;
  # When the review last changed.
  changedAtUnixMs @2 :UInt64;
}

# One entry of an `ActivityPage`; its member matches the kind asked for.
struct ActivityEntry {
  union {
    # `ActivityKind.wish`.
    wish @0 :WishEntry;
    # `ActivityKind.follow`.
    follow @1 :FollowEntry;
    # `ActivityKind.progress`.
    progress @2 :ProgressEntry;
    # `ActivityKind.readingStatus`.
    readingStatus @3 :ReadingStatusEntry;
    # `ActivityKind.rating`.
    rating @4 :RatingEntry;
    # `ActivityKind.review`.
    review @5 :ReviewEntry;
  }
}

# Success payload of `Activity.list`.
struct ActivityPage {
  # The entries, in a stable order that says nothing about who they belong to.
  entries @0 :List(ActivityEntry);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Activity.list`.
struct ActivityListReply {
  union {
    # One page.
    ok @0 :ActivityPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Patrons.list`.
struct PatronListParams {
  # `PatronPage.cursor` of the page before; absent starts over.
  cursor @0 :Text $optional;
  # Most patrons to return, at most `maxActivityPage`; 0 means that many.
  limit @1 :UInt32 $optional;
}

# One patron of the library.
struct PatronEntry {
  # Their id, as events and `Activity` name them.
  patronId @0 :Text;
  # The name the library shows for them.
  name @1 :Text;
}

# Success payload of `Patrons.list`.
struct PatronPage {
  # Active patrons, in id order.
  patrons @0 :List(PatronEntry);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Patrons.list`.
struct PatronListReply {
  union {
    # One page.
    ok @0 :PatronPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Patrons.linkUrl`.
struct PatronLinkParams {
  # The outside account's own id, such as a Discord user id; at most
  # `maxPatronExternalIdBytes`. The patron never sees it.
  externalId @0 :Text;
  # How the patron knows that account, such as a user name; at most
  # `maxPatronLinkLabelBytes`. Shown where they confirm.
  label @1 :Text;
}

# Success payload of `Patrons.linkUrl`.
struct PatronLinkUrl {
  # The address to hand to the person, privately: whoever opens it first and
  # signs in is linked. It works once.
  url @0 :Text;
  # When it stops working.
  expiresAtUnixMs @1 :UInt64;
}

# Result union of `Patrons.linkUrl`; `unavailable` while the library has no
# address patrons can open.
struct PatronLinkUrlReply {
  union {
    # The address.
    ok @0 :PatronLinkUrl;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `Patrons.linked`.
struct PatronLinked {
  # The linked patron; absent when the account is linked to nobody, or to a
  # patron who is disabled.
  patronId @0 :Text $optional;
}

# Result union of `Patrons.linked`.
struct PatronLinkedReply {
  union {
    # The link, or none.
    ok @0 :PatronLinked;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Whom a link code is for.
enum LinkCodeKind {
  # The patron who made it, to link an account elsewhere to them.
  patron @0;
  # The library, made by an Administrator, to connect something the plugin
  # serves for everyone, such as a chat server.
  library @1;
}

# JSON body of the message the host puts on the queue `[link_codes]` names
# when someone makes a code. It never carries the code itself: a plugin whose
# service must recognize the code compares hashes.
struct LinkCodeMade {
  # Whom the code is for.
  kind @0 :LinkCodeKind;
  # SHA-256 of the code's `linkCodeChars` capital characters, as unpadded
  # base64url.
  codeHash @1 :Text;
  # When the code stops working.
  expiresAtUnixMs @2 :UInt64;
}

# Params of `Patrons.redeemCode`. Exactly one of `code` and `codeHash` is set.
struct RedeemCodeParams {
  # Whom the code must be for; one for the other is `not_found`.
  kind @0 :LinkCodeKind;
  # The code as the person typed it: spaces, hyphens and small letters do not
  # matter, and `O`, `I` and `L` read as digits.
  code @1 :Text $optional;
  # The code's hash instead, as `LinkCodeMade.codeHash`.
  codeHash @2 :Text $optional;
  # For a patron's code, the own id of the account it was typed from
  # (`PatronLinkParams.externalId`); absent for a library's.
  externalId @3 :Text $optional;
  # For a patron's code, how the patron knows that account
  # (`PatronLinkParams.label`); absent for a library's.
  label @4 :Text $optional;
}

# Success payload of `Patrons.redeemCode`.
struct CodeRedeemed {
  # The patron the account is now linked to; absent for a library's code.
  patronId @0 :Text $optional;
}

# Result union of `Patrons.redeemCode`.
struct RedeemCodeReply {
  union {
    # The code was used up.
    ok @0 :CodeRedeemed;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One WebSocket message, or one chunk of a `tls://` stream (always
# `binary`).
struct SocketFrame {
  union {
    # Text message, UTF-8.
    text @0 :Text;
    # Binary message.
    binary @1 :Data;
  }
}

# One request header on `Sockets.connect`.
struct SocketHeader {
  # Header name; the broker refuses hop-by-hop and WebSocket handshake names.
  name @0 :Text;
  # Header value. May carry a credential: the host never logs it.
  value @1 :Text;
}

# A heartbeat the broker answers itself: when `request` arrives byte for byte,
# it sends `response` and does not wake the guest.
struct SocketAutoResponse {
  # Frame to match, at most `maxSocketAutoResponseBytes`.
  request @0 :SocketFrame;
  # Frame to send back, at most `maxSocketAutoResponseBytes`.
  response @1 :SocketFrame;
}

# How the broker recognizes one incoming frame of at most
# `maxSocketAutoResponseBytes`; a longer frame never matches.
struct SocketFrameMatch {
  union {
    # The same frame, byte for byte.
    exact @0 :SocketFrame;
    # A JSON object, as text. A text frame matches when it is a JSON object
    # whose top-level members include every member given here with an equal
    # value, whatever else it holds: `{"type":"pong"}` matches
    # `{"type":"pong","at":1700000000}`.
    json @1 :Text;
  }
}

# A heartbeat the broker sends on a timer (`Sockets.setHeartbeat`).
#
# The first beat goes out after a random part of the interval, then one every
# interval. Setting a heartbeat again with the same interval replaces what is
# sent and keeps the timer, so a guest may update a sequence number after
# each message; a different interval starts the timer again.
struct SocketHeartbeat {
  # Frame to send, 1 to `maxSocketAutoResponseBytes` bytes. Ignored when
  # `intervalMs` is zero.
  frame @0 :SocketFrame;
  # Time between beats, `minSocketHeartbeatMs` to `maxSocketHeartbeatMs`;
  # zero stops the heartbeat.
  intervalMs @1 :UInt32;
  # Frames that acknowledge a beat, at most `maxSocketHeartbeatMatches`. The
  # broker keeps them from the guest. With any here, a beat still
  # unacknowledged when the next one is due ends the socket: the broker drops
  # the connection and `closed` reports 1006. Empty checks nothing.
  acks @2 :List(SocketFrameMatch);
  # Frames by which the server asks for a beat at once, at most
  # `maxSocketHeartbeatMatches`. The broker answers with `frame`, keeps them
  # from the guest and leaves the timer alone.
  requests @3 :List(SocketFrameMatch);
}

# Arguments of `Sockets.connect`.
struct SocketConnectRequest {
  # `wss://` or `ws://` URL, at most `maxSocketUrlBytes`, or
  # `tls://host:port` for a raw TLS byte stream (port required, nothing
  # after it). The host must be on the plugin's network grant; a `tls://`
  # stream needs a `tcp` grant for that host and port.
  url @0 :Text;
  # Requested subprotocols, at most `maxSocketHeaders`; on a `tls://`
  # stream, the ALPN protocol ids to offer (visible ASCII, 1 to 255 bytes).
  protocols @1 :List(Text);
  # Extra request headers, at most `maxSocketHeaders`; none on `tls://`.
  headers @2 :List(SocketHeader);
  # Heartbeats the broker answers, at most `maxSocketAutoResponses`; none on
  # `tls://`.
  autoResponses @3 :List(SocketAutoResponse);
  # Initial attachment, at most `maxSocketAttachmentBytes`.
  attachment @4 :Data;
  # `tls://` only: DER root certificates, at most `maxSocketTrustAnchors` of
  # at most `maxSocketTrustAnchorBytes` each, that the server's chain must
  # end in instead of Mozilla's roots, for a service that signs its own
  # (an ngrok or Cloudflare Tunnel agent endpoint). Empty uses Mozilla's.
  trustAnchors @5 :List(Data);
  # `tls://` only: the DNS name to send as SNI and to check the server's
  # certificate against, for an endpoint reached at one name that answers
  # for another (a Cloudflare Tunnel edge, dialed at `region1.v2.argotunnel.com`
  # and serving `h2.cftunnel.com`). It must be on a `tcp` grant for the
  # URL's port too, so it can't route past the grant by name. At most
  # `maxSocketServerNameBytes`; empty uses the URL's host.
  serverName @6 :Text;
}

# One open host-brokered socket.
struct SocketInfo {
  # Host-minted socket id, stable for the socket's life.
  socket @0 :Text;
  # URL the socket was opened to, without credentials.
  url @1 :Text;
  # Subprotocol the server chose (on `tls://`, the negotiated ALPN id);
  # empty when none.
  protocol @2 :Text $optional;
  # Current attachment.
  attachment @3 :Data;
}

# Result union of `Sockets.connect`.
struct SocketConnectReply {
  union {
    # Success: the handshake finished and the socket is open.
    ok @0 :SocketInfo;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `Sockets.list`.
struct SocketList {
  # Open sockets, oldest first.
  sockets @0 :List(SocketInfo);
}

# Result union of `Sockets.list`.
struct SocketListReply {
  union {
    # Success: the open sockets.
    ok @0 :SocketList;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Reply of `SocketHandler.message`.
struct SocketMessageReply {
  union {
    # Success: what the guest asks of the host after the message.
    ok @0 :SocketMessageOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# What a guest asks of the host after handling one pushed message.
struct SocketMessageOk {
  # True asks the host to call `Integration.pollEvents` now, while the
  # guest is awake, instead of at the next scheduled poll: the message
  # announced something the poll hands over (a new user). The host ignores
  # it for a plugin whose host schedules no poll.
  pollEvents @0 :Bool;
}

# Argument of `SocketHandler.message`.
struct SocketMessage {
  # Socket the message arrived on.
  socket @0 :Text;
  # The message.
  frame @1 :SocketFrame;
  # The socket's attachment when the message arrived.
  attachment @2 :Data;
}

# Argument of `SocketHandler.closed`.
struct SocketClosed {
  # Socket that closed; its id is not reused.
  socket @0 :Text;
  # WebSocket close code; 1006 when the connection dropped without one.
  code @1 :UInt16;
  # Close reason the peer sent; empty when none.
  reason @2 :Text $optional;
  # True when the close handshake completed.
  clean @3 :Bool;
  # The socket's last attachment.
  attachment @4 :Data;
}

# One header field on an `Origin.fetch` request or response.
struct OriginHeader {
  # Field name, an HTTP token; the host refuses hop-by-hop names.
  name @0 :Text;
  # Field value, visible ASCII, spaces and tabs. May carry a credential (a
  # cookie, an authorization): the host never logs it.
  value @1 :Text;
}

# The head of one public request a relay `ingress` plugin carries
# (`Origin.fetch`). Its scheme is `https` and its authority is the library's
# public origin; neither is the plugin's to choose.
struct OriginRequest {
  # Request method, an HTTP token (`GET`, `PUT`, ...).
  method @0 :Text;
  # Path and query in origin form (`/api/status?x=1`), at most
  # `maxOriginTargetBytes`.
  target @1 :Text;
  # Request header fields in order, at most `maxOriginHeaders` and
  # `maxOriginHeaderBytes`. `host` and forwarding headers are ignored.
  headers @2 :List(OriginHeader);
  # IP address of the client, from the provider's own connection metadata;
  # empty when the provider gives none.
  clientAddress @3 :Text $optional;
}

# The library's answer to an `Origin.connect` it did not upgrade: an
# ordinary response (`401`, `403`, `404`, ...) for the plugin to hand back
# to the client.
struct OriginRefusal {
  # HTTP status code, 200 to 599 and never `101`.
  status @0 :UInt16;
  # Response header fields in order, at most `maxOriginHeaders` and
  # `maxOriginHeaderBytes`.
  headers @1 :List(OriginHeader);
  # Response body, at most `maxOriginRefusalBodyBytes`.
  body @2 :Data;
}

# Success payload of `Origin.connect`.
struct OriginConnected {
  union {
    # The library accepted the upgrade; the socket is open in
    # `Bindings.sockets`. Its `protocol` is the subprotocol the library
    # chose.
    socket @0 :SocketInfo;
    # The library answered without upgrading.
    refused @1 :OriginRefusal;
  }
}

# Result union of `Origin.connect`.
struct OriginConnectReply {
  union {
    # Success: an open socket or the library's refusal.
    ok @0 :OriginConnected;
    # Typed failure: the request was refused before the library saw it
    # (`invalid_params`, `forbidden` without `[sockets]`, `limit_exceeded`
    # when the instance holds `maxOriginSocketsPerInstance`) or the library
    # is unavailable.
    err @1 :PluginError;
  }
}

# Success payload of `Ingress.start`.
struct IngressStarted {
  # The public origin now serving: `https://` and a host name, no port, path
  # or trailing slash, at most `maxIngressOriginBytes` after the scheme.
  origin @0 :Text;
}

# Result union of `Ingress.start`.
struct IngressStartReply {
  union {
    # Success: the address is up.
    ok @0 :IngressStarted;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `Webhooks.url`.
struct WebhookUrl {
  # Absolute `https://` URL; empty when the library cannot be reached from
  # the Internet or webhooks are turned off, and the plugin should use its
  # fallback.
  url @0 :Text $optional;
}

# Result union of `Webhooks.url`.
struct WebhookUrlReply {
  union {
    # Success: the URL, or none.
    ok @0 :WebhookUrl;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Arguments of `Webhooks.pull`.
struct WebhookPullRequest {
  # `[[webhooks]]` name.
  name @0 :Text;
  # Most deliveries to lease, 1 to `maxWebhookPullBatch`.
  batchSize @1 :UInt32;
  # How long leased deliveries stay hidden from the next pull, in
  # milliseconds, at most `maxWebhookVisibilityMs`; zero means one minute.
  visibilityTimeoutMs @2 :UInt32;
}

# One request header kept with a delivery.
struct WebhookHeader {
  # Lowercase header name, one the row's `headers` names or `content-type`.
  name @0 :Text;
  # Header value as received.
  value @1 :Text;
}

# One stored request, leased to the guest.
struct WebhookDelivery {
  # Lease id for `ack`, at most `maxWebhookLeaseIdBytes`; a new one each
  # time the delivery is pulled.
  leaseId @0 :Text;
  # When the host stored the request, in Unix milliseconds.
  receivedAtUnixMs @1 :UInt64;
  # How many times this delivery has been pulled, counting this one.
  attempt @2 :UInt32;
  # Kept request headers, in the order the row names them.
  headers @3 :List(WebhookHeader);
  # Request body as received, at most the row's `max_body_bytes`.
  body @4 :Data;
}

# Success payload of `Webhooks.pull`.
struct WebhookPullPage {
  # Leased deliveries, oldest first.
  deliveries @0 :List(WebhookDelivery);
  # True when the host dropped deliveries for this webhook since the last
  # pull (the waiting cap was full or a delivery expired unacknowledged):
  # the guest should treat what it follows as incomplete.
  missed @1 :Bool;
}

# Result union of `Webhooks.pull`.
struct WebhookPullReply {
  union {
    # Success: the leased deliveries.
    ok @0 :WebhookPullPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `Ingress.health`.
struct IngressHealth {
  # True when the address is serving.
  serving @0 :Bool;
  # Why it is not serving, for the operator; empty when serving.
  detail @1 :Text $optional;
}

# Result union of `Ingress.health`.
struct IngressHealthReply {
  union {
    # Success: the provider's view of the address.
    ok @0 :IngressHealth;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Arguments of `Webhooks.ack`.
struct WebhookAckRequest {
  # `[[webhooks]]` name.
  name @0 :Text;
  # Leases whose deliveries are done and are deleted.
  acks @1 :List(Text);
  # Leases whose deliveries the next pull offers again.
  retries @2 :List(Text);
}

# Argument of `WebhookHandler.delivered`.
struct WebhookDelivered {
  # `[[webhooks]]` name.
  name @0 :Text;
  # Deliveries waiting for this webhook when the host called.
  waiting @1 :UInt32;
}

# Argument of `WebhookHandler.respond`.
struct WebhookRequest {
  # `[[webhooks]]` name.
  name @0 :Text;
  # When the host received the request, in Unix milliseconds.
  receivedAtUnixMs @1 :UInt64;
  # When the host stops waiting for the answer, in Unix milliseconds.
  deadlineUnixMs @2 :UInt64;
  # Kept request headers, in the order the row names them.
  headers @3 :List(WebhookHeader);
  # Request body as received, at most the row's `max_body_bytes`.
  body @4 :Data;
}

# What the host sends back to a webhook's caller. The host adds headers that
# keep a browser from running or sniffing it, since the route shares the
# library's origin.
struct WebhookResponse {
  # HTTP status, 200 to 299 or 400 to 599.
  status @0 :UInt16;
  # `application/json`, `text/plain`, `application/xml` or `text/xml`, with
  # at most a `charset=utf-8` parameter. Empty only without a body.
  contentType @1 :Text $optional;
  # Response body, at most `maxWebhookResponseBytes`; empty for status 204.
  body @2 :Data;
}

# Result union of `WebhookHandler.respond`.
struct WebhookRespondReply {
  union {
    # Success: the response to send.
    ok @0 :WebhookResponse;
    # Typed failure; `code` is a `PluginErrorCode` wire string. The caller
    # gets status 503 and none of the message.
    err @1 :PluginError;
  }
}

# What kind of grant the operator gave a guided setup (`ProvisionGrant`).
enum ProvisionGrantKind {
  # No grant: `deprovision` uses the instance's stored secrets.
  none @0;
  # An API token the operator created at the provider and pasted.
  apiToken @1;
  # An OAuth access token from the provider's sign-in.
  oauthAccessToken @2;
}

# A short-lived credential for one guided setup run. The host never stores
# or logs it; the plugin uses it only during the call.
struct ProvisionGrant {
  # Kind of grant.
  kind @0 :ProvisionGrantKind;
  # The token; empty for `none`. At most `maxProvisionTokenBytes`.
  token @1 :Text $optional;
  # When the token expires (UTC Unix milliseconds); zero when unknown or it
  # does not expire.
  expiresAtUnixMs @2 :UInt64 $optional;
}

# Arguments of `Provisioning.provision`.
struct ProvisionRequest {
  # The operator's grant; never `none`.
  grant @0 :ProvisionGrant;
  # The operator's choices as a JSON object keyed by `[provisioning] inputs`
  # setting keys (`{"bucket": "books"}`); `{}` when none were asked for.
  inputsJson @1 :Text;
}

# One credential a guided setup returns for the host to seal.
struct ProvisionedSecret {
  # A `secret` setting key listed in `[provisioning] outputs`.
  key @0 :Text;
  # The credential, at most `maxProvisionSecretBytes`.
  value @1 :Text;
}

# Success payload of `Provisioning.provision`.
struct Provisioned {
  # Non-secret settings to store, as a JSON object keyed by setting keys
  # listed in `[provisioning] outputs`; at most `maxProvisionSettingsBytes`.
  settingsJson @0 :Text;
  # Credentials to seal; each key at most once.
  secrets @1 :List(ProvisionedSecret);
  # Short lines for the setup screen ("Created bucket books"), at most
  # `maxProvisionSummaryLines` of `maxProvisionSummaryLineBytes`. Never a
  # credential.
  summary @2 :List(Text);
}

# Result union of `Provisioning.provision`.
struct ProvisionReply {
  union {
    # Success: what to store.
    ok @0 :Provisioned;
    # Typed failure: `invalid_params` for a refused choice, `unauthorized`
    # or `forbidden` when the grant cannot do what is needed.
    err @1 :PluginError;
  }
}

# Params of `ContentSource.refreshCredentials`.
struct RefreshCredentialsParams {
  # Account whose sign-in to refresh.
  accountId @0 :Text;
  # Decrypted credential blob for this account; never log it.
  credentials @1 :Data;
  # The instance's settings as `application/json`.
  sourceConfig @2 :ExtensibleConfig;
  # Refresh when the access token expires within this many milliseconds
  # (`0` refreshes only an expired token; the largest value always
  # refreshes).
  refreshWithinMs @3 :UInt64;
}

# Success payload of `ContentSource.refreshCredentials`.
struct RefreshCredentialsResult {
  # The account's credentials after the refresh, as in
  # `ScanPage.refreshedCredentials`; empty when nothing changed. At most
  # `maxRefreshedCredentialBytes`.
  refreshedCredentials @0 :Data $optional;
  # When the access token the guest now holds expires, UTC Unix
  # milliseconds; absent when the store does not say.
  validUntilUnixMs @1 :UInt64 $optional;
}

# Result union of `ContentSource.refreshCredentials`.
struct RefreshCredentialsReply {
  union {
    # Success: the refreshed credentials, if any, and their expiry.
    ok @0 :RefreshCredentialsResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Arguments of `Provisioning.deprovision`.
struct DeprovisionRequest {
  # The operator's grant, or kind `none` to use the stored secrets.
  grant @0 :ProvisionGrant;
}

# Params of `RemoteLibrary.pollEvents`.
struct EventPollParams {
  # The host calls `ackEvents` with every user it passes on, so the guest
  # keeps returning a user until it is acknowledged. False from hosts that
  # predate `ackEvents`: the guest then treats a returned user as delivered.
  ackFollows @0 :Bool;
}

# Params of `RemoteLibrary.ackEvents`.
struct EventAckParams {
  # `ExternalUser.externalUserId` of each user the host passed on.
  externalUserIds @0 :List(Text);
}

# Params of `RemoteLibrary.listeningSessions`.
struct ListeningSessionsParams {
  # The cursor of the last page the host stored, as the guest wrote it.
  # Empty asks from the beginning of the history.
  cursor @0 :Text;
}

# One stretch of listening the remote library recorded.
struct ListeningSession {
  # Provider-scoped session id. The host stores one session per id: the same
  # id sent again replaces what was stored.
  sessionId @0 :Text;
  # Provider-scoped user id, as `ListeningProgress.externalUserId` names it.
  externalUserId @1 :Text;
  # Amazon ASIN when known.
  asin @2 :Text $optional;
  # ISBN when known. A session with no identifier the library holds is not
  # stored.
  isbn @3 :Text $optional;
  # When listening began, as unix milliseconds (UTC).
  startedAtUnixMs @4 :UInt64;
  # When it last moved on, as unix milliseconds (UTC); never before
  # `startedAtUnixMs`.
  endedAtUnixMs @5 :UInt64;
  # Time spent listening in between, in seconds; pauses do not count.
  listenedSeconds @6 :Float64;
}

# Success payload of `RemoteLibrary.listeningSessions`.
struct ListeningSessionsResult {
  # Sessions that are new or changed since the cursor; at most `maxListPage`.
  items @0 :List(ListeningSession);
  # Opaque position after this page, at most `maxScalarBytes`. The host
  # stores it once the page is written.
  cursor @1 :Text;
  # True when the host should ask again now with the new cursor.
  more @2 :Bool;
}

# Result union of `RemoteLibrary.listeningSessions`.
struct ListeningSessionsReply {
  union {
    # Success: one page of sessions.
    ok @0 :ListeningSessionsResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One of the three observability signals, as Cloudflare Workers
# Observability separates them.
enum ObservabilitySignal {
  # Log records: invocation logs, custom logs and errors.
  logs @0;
  # Spans from automatic instrumentation.
  traces @1;
  # Metric data points: built-in metrics and custom metrics.
  metrics @2;
  # Plugins' custom data points as written (`[[metrics.datasets]]`),
  # unaggregated, for a local store (`[observability] store = true`).
  dataPoints @3;
  # Finished units of work with the logs and exceptions recorded while
  # they ran, for a tail consumer (Cloudflare's Tail Workers).
  tail @4;
}

# How `ObservabilityBatch.body` is encoded.
enum ObservabilityEncoding {
  # OTLP/HTTP JSON (`application/json`), as Cloudflare destinations send.
  otlpJson @0;
  # OTLP/HTTP binary protobuf (`application/x-protobuf`).
  otlpProtobuf @1;
  # Bookclerk's records document (`application/json`), logs only: a
  # `resource` object of string attributes and a `records` array, each
  # record mirroring the OTLP log data model with plain JSON values, for
  # destinations that speak another protocol (Loki, Splunk HEC, syslog,
  # GELF). The SDKs parse it and format it for those protocols.
  records @2;
}

# Aggregation temporality of the sums and histograms in a metrics batch.
enum MetricsTemporality {
  # Totals since the process started.
  cumulative @0;
  # Totals since the previous collection.
  delta @1;
}

# One batch of one signal, handed to an `ObservabilityDestination`
# handler.
struct ObservabilityBatch {
  # Which signal the body carries; matches the handler called.
  signal @0 :ObservabilitySignal;
  # How the body is encoded: the plugin's `[observability] encoding`.
  encoding @1 :ObservabilityEncoding;
  # One OTLP export request (`ExportLogsServiceRequest`,
  # `ExportTraceServiceRequest` or `ExportMetricsServiceRequest`) in
  # `encoding`, or a records document for `records`, or for `tail` a JSON
  # array of tail items whatever the encoding; already redacted. At most
  # `maxObservabilityBatchBytes`.
  body @2 :Data;
  # Log records, spans or metric data points in `body`.
  recordCount @3 :UInt32;
  # Which send of this batch this is: 1 for the first, higher on a retry.
  attempt @4 :UInt32;
  # Records of this signal the host dropped for this destination since its
  # previous batch (buffer full, record too large, batch given up); zero
  # when none.
  droppedRecords @5 :UInt64 $optional;
  # Temporality of the sums and histograms in a metrics batch; `cumulative`
  # for logs and traces.
  temporality @6 :MetricsTemporality;
  # Time of the batch's oldest record (a log's time, a span's start, a
  # data point's time), in nanoseconds since the Unix epoch.
  firstTimeUnixNano @7 :UInt64 $exact;
  # Time of the batch's newest record, in nanoseconds since the Unix epoch.
  lastTimeUnixNano @8 :UInt64 $exact;
}

# Some records of a batch were refused for good (OTLP partial success).
struct ObservabilityPartial {
  # Records the platform refused.
  rejectedRecords @0 :UInt64;
  # The platform's reason, at most `maxObservabilityMessageBytes`.
  message @1 :Text $optional;
}

# The platform asked for the batch again later.
struct ObservabilityRetry {
  # How long to wait first, in milliseconds (an HTTP `Retry-After`); zero
  # when the platform did not say, and the host backs off on its own. At
  # most `maxObservabilityRetryAfterMs`.
  retryAfterMs @0 :UInt32 $optional;
  # Why, at most `maxObservabilityMessageBytes`.
  message @1 :Text $optional;
}

# What became of one batch.
struct ObservabilityOutcome {
  union {
    # The platform took every record.
    ok @0 :Void;
    # The platform took the batch but refused some records; never retried.
    partial @1 :ObservabilityPartial;
    # The batch was not taken and may succeed later (OTLP 408, 429, 502,
    # 503, 504 or a network failure).
    retry @2 :ObservabilityRetry;
    # The batch was refused for good; the reason, at most
    # `maxObservabilityMessageBytes`.
    failed @3 :Text;
  }
}

# Result union of the `ObservabilityDestination` handlers.
struct ObservabilityReply {
  union {
    # The batch's outcome.
    ok @0 :ObservabilityOutcome;
    # Typed failure of the plugin itself (the host treats `unavailable`,
    # `rate_limited`, `deadline_exceeded` and `cancelled` as a retry, any
    # other code as `failed`).
    err @1 :PluginError;
  }
}

# One read-only query of a local store's logs, spans and metrics.
struct ObservabilityQuery {
  # One SQL `SELECT` (or `WITH ... SELECT`) over the `logs`, `spans` and
  # `metrics` tables, at most `maxObservabilityQuerySqlBytes`.
  sql @0 :Text;
  # Oldest record time the query reads, in nanoseconds since the Unix
  # epoch; the store skips files wholly older.
  startTimeUnixNano @1 :UInt64 $exact;
  # Record time the query reads up to (exclusive), in nanoseconds since the
  # Unix epoch; the store skips files wholly newer.
  endTimeUnixNano @2 :UInt64 $exact;
  # Most rows to answer, 1 to `maxObservabilityQueryRows`.
  maxRows @3 :UInt32;
  # Rows other nodes' stores hold in memory (`hotRows` answers), read as
  # part of their tables; at most `maxObservabilityQueryExtraTables`.
  extraRows @4 :List(ObservabilityHotTable);
  # Files the store skips because `extraRows` already holds their rows
  # (other stores' page-outs in flight); at most
  # `maxObservabilityQuerySkipKeys`.
  skipKeys @5 :List(Text);
  # Files other nodes' stores wrote for this query instead of handing their
  # rows over (`ObservabilityHotReply.pagedOutFiles`), spelled as there; at
  # most `maxObservabilityQueryPagedOutKeys`. The store reads them after
  # everything else and leaves out those that pass what one query may read,
  # naming them in `ObservabilityRows.omittedKeys`, rather than refuse the
  # query as it does for any other file.
  pagedOutKeys @6 :List(Text);
}

# What `ObservabilityDestination.hotRows` asks a local store for.
struct ObservabilityHotRequest {
  # Table names (`logs`, `spans`, `metrics`) whose rows to hand over.
  tables @0 :List(Text);
  # Oldest record time wanted, in nanoseconds since the Unix epoch.
  startTimeUnixNano @1 :UInt64 $exact;
  # Record time wanted up to (exclusive), in nanoseconds since the Unix
  # epoch; 0 for no end.
  endTimeUnixNano @2 :UInt64 $exact;
  # Most bytes the answer may carry, Parquet and `skipKeys` together, at
  # most `maxObservabilityHotRowsBytes`.
  maxBytes @3 :UInt32;
}

# One table's rows, as one zstd-compressed Parquet file in the table's
# columns.
struct ObservabilityHotTable {
  # The table (`logs`, `spans` or `metrics`).
  table @0 :Text;
  # The Parquet bytes.
  parquet @1 :Data;
}

# The rows a store held in memory.
struct ObservabilityHotRows {
  # One entry per table that held rows in range.
  tables @0 :List(ObservabilityHotTable);
  # Keys of the store's files being written now, whose rows `tables`
  # already holds; at most `maxObservabilityHotSkipKeys`, each 1 to 1,024
  # visible ASCII bytes (no space, quote or backslash), and counted in
  # `maxBytes`.
  skipKeys @1 :List(Text);
}

# What `ObservabilityDestination.hotRows` answered.
struct ObservabilityHotReply {
  union {
    # The rows in memory.
    rows @0 :ObservabilityHotRows;
    # The rows did not fit `maxBytes`, so the store wrote them to its
    # files, where the asking store reads them like any other file. A store
    # that can name those files answers `pagedOutFiles` instead.
    pagedOut @1 :Void;
    # Why the store could not answer (`unsupported` for a destination that
    # is not a store).
    err @2 :PluginError;
    # As `pagedOut`, with the files named, so the asking store can leave
    # them out when they pass what its query may read.
    pagedOutFiles @3 :ObservabilityPagedOutFiles;
  }
}

# The files a store wrote its rows to for one query.
struct ObservabilityPagedOutFiles {
  # Their keys, at most `maxObservabilityHotSkipKeys`, each 1 to 1,024
  # visible ASCII bytes (no space, quote or backslash), and together at
  # most `maxBytes`. An `observabilityHotRowsAfter` mark names every file
  # its writer wrote from a sequence number on. A file merged since is
  # named by what named the files it covers.
  keys @0 :List(Text);
}

# The rows a query answered.
struct ObservabilityRows {
  # Column names in result order, at most `maxObservabilityQueryColumns`.
  columns @0 :List(Text);
  # The rows as one UTF-8 JSON array of arrays, one value per column (a
  # string, number, boolean or null), at most
  # `maxObservabilityQueryReplyBytes`.
  rows @1 :Data;
  # Whether rows were left out (more matched than `maxRows`, or the rows
  # did not fit `maxObservabilityQueryReplyBytes`).
  truncated @2 :Bool;
  # The entries of `ObservabilityQuery.pagedOutKeys` whose files the store
  # left out, wholly or in part, because the query would have read too
  # much; the host names the nodes that wrote them partial.
  omittedKeys @3 :List(Text);
}

# What a query answered.
struct ObservabilityQueryReply {
  union {
    # The rows.
    ok @0 :ObservabilityRows;
    # Why the query was refused or failed (`invalid_params` for SQL the
    # store does not run, `unsupported` for a destination that is not a
    # store).
    err @1 :PluginError;
  }
}

# Which parts of an account holder's own state a call or capability covers.
struct PersonalFields {
  # Listening position and runtime.
  position @0 :Bool;
  # Finished flag.
  finished @1 :Bool;
  # Overall, performance and story star ratings.
  ratings @2 :Bool;
  # Review title and text.
  review @3 :Bool;
  # Reading status (want to read, reading, read, did not finish).
  readingStatus @4 :Bool;
  # The dates the account holder started and finished the title.
  readingDates @5 :Bool;
}

# Whether the account holder marked a title finished on the store.
enum FinishedState {
  # The store did not say, or the field was not asked for.
  unknown @0;
  # Not finished (never finished, or marked unfinished again).
  unfinished @1;
  # Finished.
  finished @2;
}

# Params of `ContentSource.readPersonalState`.
struct ReadPersonalStateParams {
  # Account whose holder's state is read; always one of the plugin's
  # connected accounts.
  accountId @0 :Text;
  # Host-loaded credential blob for `accountId`.
  credential @1 :AccountCredential;
  # Store product ids, as the account's scan listed them; at most
  # `maxPersonalStateBatch`. Empty asks for every title whose state changed
  # since `syncToken` (all titles with any state when `syncToken` is empty).
  productIds @2 :List(Text);
  # Opaque token from the previous reply's `syncToken`; empty for a full
  # read. Ignored when `productIds` is not empty.
  syncToken @3 :Text;
  # Opaque position from the previous reply's `nextCursor`; empty on the
  # first page. At most `maxScanCursorBytes`.
  cursor @4 :Text;
  # The fields the host wants; the guest may leave the rest unknown.
  fields @5 :PersonalFields;
  # For a store matched by identifiers (`PersonalMatch.identifiers`): the
  # titles in `productIds`, in the same order, with their identifiers.
  # Empty for a store matched by product id, except when the host asks
  # whether wished titles are on its want-to-read list
  # (`CatalogCapabilities.wantedTitles`): the account holds none of them,
  # so `productIds` then holds the host's keys and not the store's ids.
  titles @6 :List(PersonalTitleRef);
}

# One title's own state for the account holder on the store. Every change
# time is unix milliseconds (UTC) when the store said when the value last
# changed, and 0 when it did not (the host then treats a changed value as
# changed when it read it).
struct PersonalStateEntry {
  # Store product id, as the account's scan listed it.
  productId @0 :Text;
  # Listening position in milliseconds from the start; 0 with
  # `positionChangedAtUnixMs` 0 means unknown.
  positionMs @1 :UInt64 $optional;
  # When the position last changed.
  positionChangedAtUnixMs @2 :UInt64 $optional;
  # The recording's runtime in milliseconds when known, so the host can
  # check the position belongs to the same timeline.
  runtimeMs @3 :UInt64 $optional;
  # Finished flag.
  finished @4 :FinishedState;
  # When the finished flag last changed.
  finishedChangedAtUnixMs @5 :UInt64 $optional;
  # Overall rating, 1 to 5 whole stars, for a store whose scale declares
  # `RatingScale.dimensions` (any other store uses `ratingSteps`); 0 means
  # unrated.
  ratingOverall @6 :UInt32 $optional;
  # Performance (narration) rating, 1 to 5, only with
  # `RatingScale.dimensions`; 0 means unrated.
  ratingPerformance @7 :UInt32 $optional;
  # Story rating, 1 to 5, only with `RatingScale.dimensions`; 0 means
  # unrated.
  ratingStory @8 :UInt32 $optional;
  # When any rating last changed. Three ratings of 0 with this 0 read as
  # not reported (the host keeps its own); send it with a cleared rating.
  ratingsChangedAtUnixMs @9 :UInt64 $optional;
  # Review headline; at most `maxReviewTitleBytes`. Plain text.
  reviewTitle @10 :Text $optional;
  # Review body; at most `maxReviewTextBytes`. Plain text, never HTML.
  reviewText @11 :Text $optional;
  # When the review last changed.
  reviewChangedAtUnixMs @12 :UInt64 $optional;
  # Overall rating in the store's declared `RatingScale` steps, for every
  # store whose scale does not declare `dimensions`, whole stars included
  # (a store that declares it uses `ratingOverall`, `ratingPerformance` and
  # `ratingStory`); 0 means unrated. Shares `ratingsChangedAtUnixMs`.
  ratingSteps @13 :UInt32 $optional;
  # Reading status.
  readingStatus @14 :ReadingStatus;
  # When the reading status last changed.
  readingStatusChangedAtUnixMs @15 :UInt64 $optional;
  # The day the account holder started the title, `YYYY-MM-DD`; absent
  # when not set.
  startedOn @16 :Text $optional;
  # The day the account holder finished the title, `YYYY-MM-DD`; absent
  # when not set.
  finishedOn @17 :Text $optional;
  # When either date last changed.
  readingDatesChangedAtUnixMs @18 :UInt64 $optional;
  # The store's own reference for the title (for example its book id), for
  # a title asked for by its identifiers: the host sends it back in
  # `PersonalTitleRef.storeRef`. At most `maxPersonalStoreRefBytes`.
  storeRef @19 :Text $optional;
}

# Success payload of `ContentSource.readPersonalState`.
struct ReadPersonalStateResult {
  # One entry per title with state; at most `maxPersonalStateBatch`. A title
  # asked for by id with no state on the store may be left out.
  entries @0 :List(PersonalStateEntry);
  # Opaque cursor for the next page; empty on the last page. At most
  # `maxScanCursorBytes`.
  nextCursor @1 :Text;
  # Opaque token for the next delta read, returned on the last page of a
  # delta or full read; empty when the store has none. At most
  # `maxScanCursorBytes`.
  syncToken @2 :Text;
  # New credentials when the guest refreshed the sign-in during the call;
  # empty otherwise. At most `maxRefreshedCredentialBytes`.
  refreshedCredentials @3 :Data $optional;
}

# Result union of `ContentSource.readPersonalState`.
struct ReadPersonalStateReply {
  union {
    # Success: entries and paging.
    ok @0 :ReadPersonalStateResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `ContentSource.listWantedTitles`.
struct ListWantedTitlesParams {
  # Account whose holder's list is read; always one of the plugin's
  # connected accounts.
  accountId @0 :Text;
  # Host-loaded credential blob for `accountId`.
  credential @1 :AccountCredential;
  # Opaque position from the previous reply's `nextCursor`; empty on the
  # first page. At most `maxScanCursorBytes`.
  cursor @2 :Text;
}

# One title the account holder wants to read, with what the host needs to
# find it in the library or to wish for it.
struct WantedTitle {
  # The store's own reference for the title (for example its book id), the
  # same on every read and unique in the list. At most
  # `maxPersonalStoreRefBytes`.
  storeRef @0 :Text;
  # The title's name, never blank; at most `maxWantedTitleBytes`.
  title @1 :Text;
  # The authors' names, first author first; at most `maxWantedTitleAuthors`
  # of `maxWantedTitleAuthorBytes` each.
  authors @2 :List(Text);
  # Identifiers of the work itself and of its audiobook editions, the best
  # first; at most `maxPersonalTitleIdentifiers`. A wish names the first
  # ISBN and the first ASIN.
  identifiers @3 :List(Identifier);
  # Identifiers of the work's other editions (print, ebook), used only to
  # find the work in the library; at most `maxPersonalTitleIdentifiers`.
  otherIdentifiers @4 :List(Identifier);
  # An `https` URL of the cover, when known; at most `maxWantedTitleBytes`.
  coverUrl @5 :Text $optional;
}

# Success payload of `ContentSource.listWantedTitles`.
struct WantedTitles {
  # The page's titles, at most `maxWantedTitles`. Leave out a title that is
  # no longer wanted; the whole list, over all pages, is what the account
  # holder wants now.
  titles @0 :List(WantedTitle);
  # Opaque cursor for the next page; empty on the last page. At most
  # `maxScanCursorBytes`.
  nextCursor @1 :Text;
  # New credentials when the guest refreshed the sign-in during the call;
  # empty otherwise. At most `maxRefreshedCredentialBytes`.
  refreshedCredentials @2 :Data $optional;
}

# Result union of `ContentSource.listWantedTitles`.
struct WantedTitlesReply {
  union {
    # Success: titles and paging.
    ok @0 :WantedTitles;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `ContentSource.listEpisodes`.
struct ListEpisodesParams {
  # The show's product id, as an earlier `EpisodePage.show` gave it; empty
  # when a patron names a new show by its address.
  showId @0 :Text;
  # The show's address, for a store that declares
  # `CatalogCapabilities.showAddresses`; empty for any other. Treat it like
  # a password: never log it or put it in an error. At most
  # `maxShowAddressBytes`.
  address @1 :Text $optional;
  # Opaque token from the last read's `EpisodePage.token`; empty asks for
  # every episode. At most `maxScanCursorBytes`.
  token @2 :Text;
  # Opaque position from the previous page's `nextCursor`; empty on the first
  # page. At most `maxScanCursorBytes`.
  cursor @3 :Text;
  # Most episodes the host wants on the page, 1 to `maxEpisodePage`; the host
  # always sends an explicit value.
  limit @4 :UInt32;
}

# What an episode is to its show.
enum EpisodeKind {
  # An ordinary episode, or the show does not say.
  full @0;
  # Announces the show, a season or an episode.
  trailer @1;
  # Extra material beside the ordinary episodes.
  bonus @2;
}

# One episode of a show.
struct Episode {
  # The episode's record. `productId` is the store's own id for it, the same
  # on every read and free of the show's address; `parentProductId` is the
  # show's; `accountId` is empty. `lengthMinutes` is the length rounded up.
  record @0 :ScanBook;
  # What the episode is to its show.
  kind @1 :EpisodeKind;
  # The season it belongs to, from 1; 0 when the show does not say.
  season @2 :UInt32;
  # Its number, within the season when there is one, from 1; 0 when the show
  # does not say.
  number @3 :UInt32;
  # Its exact length in milliseconds; 0 when unknown.
  durationMs @4 :UInt64;
  # An `https` or `http` page about the episode, when the show links one
  # that is not itself a secret. At most `maxShowAddressBytes`.
  url @5 :Text $optional;
}

# Success payload of `ContentSource.listEpisodes`: one page of a show.
struct EpisodePage {
  # The show's own record: `workKind` is `podcast`, `productId` its id at the
  # store and `parentProductId` empty. On every first page that is not
  # `unchanged`; an empty `productId` everywhere else.
  show @0 :ScanBook;
  # The page's episodes, newest first; at most `maxEpisodePage`. With a
  # `token` sent, a store may leave out episodes that have not changed since.
  episodes @1 :List(Episode);
  # Opaque position of the next page; empty on the last. At most
  # `maxScanCursorBytes`; never the cursor this page answered.
  nextCursor @2 :Text;
  # On the last page: the opaque token for the show's next read (what tells
  # an unchanged feed from a changed one). At most `maxScanCursorBytes`.
  token @3 :Text;
  # True when nothing changed since the `token` sent: no show and no
  # episodes follow.
  unchanged @4 :Bool;
  # How long the host should wait before it looks again, in milliseconds
  # from now, by the show's own habits and wishes; 0 leaves it to the host.
  # The host keeps it between 15 minutes and 31 days.
  nextCheckMs @5 :UInt64;
  # True when the show says it has ended and publishes nothing more.
  ended @6 :Bool;
  # The show's new address, when it has moved for good; the host sends that
  # one from then on. At most `maxShowAddressBytes`.
  movedTo @7 :Text $optional;
  # The show's own web page, `https` or `http`. At most
  # `maxShowAddressBytes`.
  website @8 :Text $optional;
  # True when the show asks directories not to list it, or its address looks
  # like one person's own (it carries a name, password or key, or belongs to
  # a membership service).
  personal @9 :Bool;
}

# Result union of `ContentSource.listEpisodes`.
struct EpisodePageReply {
  union {
    # Success: one page of the show.
    ok @0 :EpisodePage;
    # Typed failure; `code` is a `PluginErrorCode` wire string. `not_found`
    # means the address answers with no show.
    err @1 :PluginError;
  }
}

# One title's change in `ContentSource.writePersonalState`.
struct PersonalStateChange {
  # The fields to save; the others in `entry` are ignored. Only fields the
  # store declares in `CatalogCapabilities.personalWrites`.
  fields @0 :PersonalFields;
  # The values to save; `entry.productId` names the title. A rating of 0
  # clears that rating; an empty review clears the review; a position of 0
  # with a change time is a restart (the patron started the book over).
  entry @1 :PersonalStateEntry;
}

# Params of `ContentSource.writePersonalState`.
struct WritePersonalStateParams {
  # Account whose holder's state is saved.
  accountId @0 :Text;
  # Host-loaded credential blob for `accountId`.
  credential @1 :AccountCredential;
  # The changes; at most `maxPersonalStateBatch`, one per product id.
  changes @2 :List(PersonalStateChange);
}

# What happened to one change of `ContentSource.writePersonalState`.
enum PersonalWriteStatus {
  # The store did not answer for this change; the host retries it later.
  unknown @0;
  # The store saved every field of the change.
  applied @1;
  # The store refused the change (see `PersonalWriteOutcome.code`); the
  # host does not resend it until the value changes again.
  refused @2;
  # The store failed for a reason that may pass (throttled, unavailable);
  # the host retries it later.
  failed @3;
}

# The outcome of one change of `ContentSource.writePersonalState`.
struct PersonalWriteOutcome {
  # Store product id of the change.
  productId @0 :Text;
  # What happened.
  status @1 :PersonalWriteStatus;
  # `PluginErrorCode` wire string when refused or failed; empty when applied.
  code @2 :Text $optional;
  # Human-readable reason; never a credential or the review text.
  message @3 :Text $optional;
}

# Success payload of `ContentSource.writePersonalState`.
struct WritePersonalStateResult {
  # One outcome per change, in any order; a change left out is `unknown`.
  outcomes @0 :List(PersonalWriteOutcome);
  # New credentials when the guest refreshed the sign-in during the call;
  # empty otherwise. At most `maxRefreshedCredentialBytes`.
  refreshedCredentials @1 :Data $optional;
  # Why the store took no more changes part-way through the batch, as a
  # `PluginErrorCode` wire string: `rate_limited` when it asked to slow
  # down, `unauthorized` when it refused the sign-in. Empty when every
  # change was tried. The outcomes still count; the host sends the changes
  # that are neither applied nor refused again, after `stopRetryAfterMs` for
  # `rate_limited`, and ends the sync for any other code. When nothing was
  # saved, fail the call with the error instead.
  stopCode @2 :Text $optional;
  # Human-readable reason for `stopCode`; never a credential.
  stopMessage @3 :Text $optional;
  # How long the store asked to be left alone, in milliseconds, with a
  # `stopCode` of `rate_limited`; 0 when it did not say.
  stopRetryAfterMs @4 :UInt64 $optional;
}

# Result union of `ContentSource.writePersonalState`.
struct WritePersonalStateReply {
  union {
    # Success: per-change outcomes.
    ok @0 :WritePersonalStateResult;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.search`.
struct BookSearch {
  # Words of a title, author, narrator or series, at most
  # `maxSearchTextBytes`; absent walks every book by title.
  query @0 :Text $optional;
  # Only what this patron may see; a patron that is disabled or does not
  # exist is refused. Absent means everything in the library.
  forPatron @1 :Text $optional;
  # The page's cursor of the call before; absent starts over.
  cursor @2 :Text $optional;
  # Most entries to return, at most `maxActivityPage`; 0 means that many.
  limit @3 :UInt32 $optional;
}

# A book in a list.
struct BookSummary {
  # The library's work id.
  workId @0 :Text;
  # Book or podcast.
  kind @1 :WorkKind;
  # Its title.
  title @2 :Text;
  # Its authors, comma-separated.
  authors @3 :Text $optional;
  # The first series it is in.
  series @4 :Text $optional;
  # Its place in `series`, as the store writes it.
  seriesPosition @5 :Text $optional;
  # Length of the longest edition held, in minutes.
  lengthMinutes @6 :UInt64 $optional;
  # When the library last got a copy of it.
  addedAtUnixMs @7 :UInt64;
}

# Success payload of `Library.search`.
struct BookPage {
  # The books: the best matches first, or by title without a query.
  books @0 :List(BookSummary);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Library.search`.
struct BookPageReply {
  union {
    # One page.
    ok @0 :BookPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.get`.
struct BookLookup {
  # The book.
  book @0 :BookRef;
  # Only what this patron may see; a patron that is disabled or does not
  # exist is refused. Absent means everything in the library.
  forPatron @1 :Text $optional;
}

# One edition of a book.
struct LibraryEdition {
  # The library's edition id, as events carry it.
  editionId @0 :Text;
  # Its title.
  title @1 :Text;
  # Audio, ebook or print.
  mediaKind @2 :MediaKind;
  # Language as a BCP 47 tag.
  language @3 :Text $optional;
  # Length in minutes.
  durationMinutes @4 :UInt64 $optional;
  # When it was published, as the store writes it.
  publishedAt @5 :Text $optional;
  # Its Audible ASIN.
  asin @6 :Text $optional;
  # Its ISBN.
  isbn @7 :Text $optional;
  # The public `https` address of its cover, as the store or a metadata source
  # gave it. It names no one, but whoever loads it is seen by that site.
  coverUrl @8 :Text $optional;
}

# What a name of the library's books is the name of.
enum LibraryNameKind {
  # A series.
  series @0;
  # A person credited as an author, or as a podcast's host.
  author @1;
  # A person credited as a narrator.
  narrator @2;
}

# A series, author or narrator.
struct LibraryName {
  # What it is.
  kind @0 :LibraryNameKind;
  # The library's id for it, as `ActivityFollowRef` takes it. A person has one
  # id, whether they are named as an author or as a narrator.
  id @1 :Text;
  # Its name.
  name @2 :Text;
}

# Success payload of `Library.get`.
struct LibraryBook {
  # The library's work id.
  workId @0 :Text;
  # Book or podcast.
  kind @1 :WorkKind;
  # Its title.
  title @2 :Text;
  # What it is about, plain text.
  description @3 :Text $optional;
  # Its place in the first series of `names`, as the store writes it.
  seriesPosition @4 :Text $optional;
  # Its genres, as the library names them.
  genres @5 :List(Text);
  # Its series, authors and narrators.
  names @6 :List(LibraryName);
  # Its editions the library knows.
  editions @7 :List(LibraryEdition);
  # Whether an account, a branch or a patron here has it. The library also
  # knows books it does not have, such as one a patron wishes for.
  held @8 :Bool;
}

# Result union of `Library.get`. A book the library does not know, or the
# patron may not see, is `not_found`.
struct LibraryBookReply {
  union {
    # The book.
    ok @0 :LibraryBook;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.names`.
struct NameQuery {
  # Series, authors or narrators.
  kind @0 :LibraryNameKind;
  # Only what this patron may see; a patron that is disabled or does not
  # exist is refused. Absent means everything in the library.
  forPatron @1 :Text $optional;
  # The page's cursor of the call before; absent starts over.
  cursor @2 :Text $optional;
  # Most entries to return, at most `maxActivityPage`; 0 means that many.
  limit @3 :UInt32 $optional;
}

# Success payload of `Library.names`.
struct NamePage {
  # The entries, by name.
  names @0 :List(LibraryName);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Library.names`.
struct NamePageReply {
  union {
    # One page.
    ok @0 :NamePage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# How far the download of an edition is. A download just asked for shows once
# its account's pace lets it start; until then the edition keeps the state of
# the attempt before, or has none.
enum DownloadState {
  # Its turn has come and it waits for its files.
  queued @0;
  # It is being downloaded.
  downloading @1;
  # Its files are in the library.
  acquired @2;
  # The last attempt failed.
  failed @3;
}

# Which downloads `Library.downloads` answers.
enum DownloadFilter {
  # Every edition a download was ever started for.
  all @0;
  # Only `DownloadState.queued`.
  queued @1;
  # Only `DownloadState.downloading`.
  downloading @2;
  # Only `DownloadState.acquired`.
  acquired @3;
  # Only `DownloadState.failed`.
  failed @4;
}

# Params of `Library.downloads`.
struct DownloadQuery {
  # Which states.
  state @0 :DownloadFilter;
  # Only the editions of this book.
  workId @1 :Text $optional;
  # The page's cursor of the call before; absent starts over.
  cursor @2 :Text $optional;
  # Most entries to return, at most `maxActivityPage`; 0 means that many.
  limit @3 :UInt32 $optional;
}

# The download of one edition.
struct DownloadEntry {
  # The book; absent only while the edition moves between works.
  workId @0 :Text $optional;
  # The edition.
  editionId @1 :Text;
  # The edition's title.
  title @2 :Text;
  # How far it is.
  state @3 :DownloadState;
  # When that last changed.
  changedAtUnixMs @4 :UInt64;
}

# Success payload of `Library.downloads`.
struct DownloadPage {
  # The downloads, by edition id.
  downloads @0 :List(DownloadEntry);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Library.downloads`.
struct DownloadPageReply {
  union {
    # One page.
    ok @0 :DownloadPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.requestDownload`.
struct DownloadAsk {
  # The book. For a work, the host takes an edition an account holds.
  book @0 :BookRef;
  # The patron who asks: only a book they may see, and only while their
  # controls let them ask for books. Absent asks for the library itself.
  forPatron @1 :Text $optional;
}

# What came of asking for a download.
enum DownloadAskOutcome {
  # The download waits for its turn.
  queued @0;
  # The book is downloaded already, or its download was asked for before.
  unchanged @1;
}

# Success payload of `Library.requestDownload`.
struct DownloadAsked {
  # What came of it.
  outcome @0 :DownloadAskOutcome;
}

# Result union of `Library.requestDownload`. A book the library does not know,
# or the patron may not see, is `not_found`; one no account can download with
# is `forbidden`.
struct DownloadAskReply {
  union {
    # What came of it.
    ok @0 :DownloadAsked;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.holdings`.
struct HoldingQuery {
  # Only holdings of this book.
  workId @0 :Text $optional;
  # Only what this patron has. Needs `library.holdings.identity:read`.
  patronId @1 :Text $optional;
  # The page's cursor of the call before; absent starts over.
  cursor @2 :Text $optional;
  # Most entries to return, at most `maxActivityPage`; 0 means that many.
  limit @3 :UInt32 $optional;
}

# That someone has an edition.
struct HoldingEntry {
  # The patron who has it, or whose store account does; absent without
  # `library.holdings.identity:read`, and for a copy of the library's own.
  patronId @0 :Text $optional;
  # The book; absent only while the edition moves between works.
  workId @1 :Text $optional;
  # The edition.
  editionId @2 :Text;
  # Plugin key of the store it comes from.
  pluginKey @3 :Text;
  # Whether the store still lets the account download it; false for a copy
  # without a store account, such as an upload.
  downloadable @4 :Bool;
  # When the library learned of it.
  addedAtUnixMs @5 :UInt64;
}

# Success payload of `Library.holdings`.
struct HoldingPage {
  # The holdings, in an order that says nothing about who they belong to.
  holdings @0 :List(HoldingEntry);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Library.holdings`.
struct HoldingPageReply {
  union {
    # One page.
    ok @0 :HoldingPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.fingerprints`.
struct FingerprintQuery {
  # The page's cursor of the call before; absent starts over.
  cursor @0 :Text $optional;
  # Most copies to return, at most `maxActivityPage`; 0 means that many. A
  # page can hold fewer while more follow.
  limit @1 :UInt32 $optional;
}

# The fingerprint of one audio file: what it sounds like, not its bytes. Two
# files of the same recording have nearly the same one.
struct AudioFingerprint {
  # How it was made (`chromaprint-1`); fingerprints of different algorithms
  # cannot be compared.
  algorithm @0 :Text;
  # Lowercase hex SHA-256 of its bytes, which names it.
  digest @1 :Text;
  # Number of 32-bit hashes in it.
  hashes @2 :UInt32;
  # Length of the audio it covers.
  durationMs @3 :UInt64;
}

# One stored copy of an edition's audio, every file of which has a
# fingerprint.
struct FingerprintedCopy {
  # The book; absent only while the edition moves between works.
  workId @0 :Text $optional;
  # The edition.
  editionId @1 :Text;
  # The edition's own identifiers, without those of its work.
  identifiers @2 :List(Identifier);
  # The store the copy was downloaded from, as its plugin's plain id
  # (`libro`); absent for an upload or when the library does not know.
  store @3 :Text $optional;
  # Its audio files in playing order, at most `maxFingerprintFiles`.
  files @4 :List(AudioFingerprint);
  # Those of `identifiers` that are the product id of the edition at the
  # store this copy came from (`store`); empty when `store` is absent or it
  # numbers its products with ids of its own. The rest may be another
  # store's, or come from a lookup that found them by the title, so only
  # these say for certain what the audio is a copy of.
  storeIdentifiers @5 :List(Identifier);
}

# Success payload of `Library.fingerprints`.
struct FingerprintPage {
  # The copies, by edition id. Copies of one edition with the same
  # fingerprints are listed once.
  copies @0 :List(FingerprintedCopy);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Library.fingerprints`.
struct FingerprintPageReply {
  union {
    # One page.
    ok @0 :FingerprintPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.fingerprint`.
struct FingerprintRead {
  # `AudioFingerprint.digest`.
  digest @0 :Text;
  # First byte to answer; one past the end answers none.
  offset @1 :UInt32;
}

# Success payload of `Library.fingerprint`.
struct FingerprintBytes {
  # At most `maxFingerprintReadBytes` of the fingerprint: a byte with the
  # algorithm's number, then every hash in time order, big-endian. All of
  # them hash to its digest.
  bytes @0 :Data;
  # How long the whole fingerprint is.
  size @1 :UInt32;
}

# Result union of `Library.fingerprint`. One the library no longer stores is
# `not_found`.
struct FingerprintBytesReply {
  union {
    # The bytes asked for.
    ok @0 :FingerprintBytes;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Library.listings`.
struct ListingQuery {
  # The page's cursor of the call before; absent starts over.
  cursor @0 :Text $optional;
  # Most listings to return, at most `maxActivityPage`; 0 means that many.
  limit @1 :UInt32 $optional;
}

# What one store says about an edition of a book. It says neither who holds
# the edition nor when they got it.
struct EditionListing {
  # The book; absent only while the edition moves between works.
  workId @0 :Text $optional;
  # The edition. An edition several stores sell has a listing of each, and one
  # of each marketplace of a store.
  editionId @1 :Text;
  # The edition's identifiers this store gives. One the library may have from
  # another store or a lookup is left out.
  identifiers @2 :List(Identifier);
  # The published package the store's plugin comes from:
  # `bookclerk/<package>` for one Bookclerk ships, else `npm/<package>`,
  # `cargo/<package>` or `pypi/<package>`. Absent for a plugin installed from
  # a folder or from another registry, whose name says something about this
  # library.
  sourcePackage @3 :Text $optional;
  # Audio, ebook or print.
  mediaKind @4 :MediaKind;
  # Title as the store lists it.
  title @5 :Text;
  # Subtitle as the store lists it.
  subtitle @6 :Text $optional;
  # Authors as the store credits them, in its order.
  authors @7 :List(Text);
  # Narrators as the store credits them, in its order.
  narrators @8 :List(Text);
  # The series the store lists it in.
  series @9 :List(SeriesEntry);
  # Publisher or imprint.
  publisher @10 :Text $optional;
  # When it was published, as the store writes it.
  publishedAt @11 :Text $optional;
  # Length in minutes.
  lengthMinutes @12 :UInt64 $optional;
  # Language code as the store gives it.
  language @13 :Text $optional;
  # Whether the store marks it abridged.
  abridgement @14 :Abridgement;
}

# Success payload of `Library.listings`.
struct ListingPage {
  # The listings, in an order that says nothing about them.
  listings @0 :List(EditionListing);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Library.listings`.
struct ListingPageReply {
  union {
    # One page.
    ok @0 :ListingPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Discover.search`.
struct StoreSearch {
  # What to look for, 2 bytes to `maxSearchTextBytes`.
  query @0 :Text;
  # Only what this patron may see; a patron that is disabled or does not
  # exist is refused. Absent means everything the stores answer.
  forPatron @1 :Text $optional;
  # The page's cursor of the call before; absent starts over.
  cursor @2 :Text $optional;
  # Most entries to return, at most `maxStoreBookPage`; 0 means that many.
  limit @3 :UInt32 $optional;
}

# A store's listing of a book, named as `BookRef` names one.
struct StoreListing {
  # Plugin key of the store.
  pluginKey @0 :Text;
  # The store's id of the book.
  productId @1 :Text;
}

# A book in the stores.
struct StoreBook {
  # The library's work id, when the library knows the book and the plugin
  # has the scope `library.books:read`.
  workId @0 :Text $optional;
  # Its title.
  title @1 :Text;
  # Its authors, comma-separated.
  authors @2 :Text $optional;
  # Its narrators, comma-separated.
  narrators @3 :Text $optional;
  # The first series it is in.
  series @4 :Text $optional;
  # Its place in `series`, as the store writes it.
  seriesPosition @5 :Text $optional;
  # Its Audible ASIN.
  asin @6 :Text $optional;
  # Its ISBN.
  isbn @7 :Text $optional;
  # Length in minutes.
  lengthMinutes @8 :UInt64 $optional;
  # The stores that list it.
  listings @9 :List(StoreListing);
}

# Success payload of `Discover.search` and `Discover.shelf`.
struct StoreBookPage {
  # The books, the best first.
  books @0 :List(StoreBook);
  # Pass it to read the next page; absent on the last one.
  cursor @1 :Text $optional;
}

# Result union of `Discover.search` and `Discover.shelf`. A shelf the patron
# does not have is `not_found`.
struct StoreBookPageReply {
  union {
    # One page.
    ok @0 :StoreBookPage;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# One shelf recommended to a patron.
struct ShelfInfo {
  # Its id, as `ShelfQuery.shelfId` takes it.
  shelfId @0 :Text;
  # Its heading.
  title @1 :Text;
  # How many books are on it.
  books @2 :UInt32;
}

# Success payload of `Discover.shelves`.
struct ShelfList {
  # The shelves, in the order the patron sees them; empty while the library
  # has not worked them out yet.
  shelves @0 :List(ShelfInfo);
}

# Result union of `Discover.shelves`.
struct ShelfListReply {
  union {
    # The shelves.
    ok @0 :ShelfList;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Params of `Discover.shelf`.
struct ShelfQuery {
  # Whose shelf. A patron that is disabled or does not exist is refused.
  patronId @0 :Text;
  # `ShelfInfo.shelfId` of the shelf.
  shelfId @1 :Text;
  # The page's cursor of the call before; absent starts over.
  cursor @2 :Text $optional;
  # Most entries to return, at most `maxStoreBookPage`; 0 means that many.
  limit @3 :UInt32 $optional;
}

# --- rust-generated: end ---

# Streamed fetch results. They carry `ByteSource` capabilities, so they sit
# outside the generated section; `src/rpc.rs` hand-writes their Rust codecs.

# One file of a fetched title, streamed to the host. The host drains the
# files one at a time in list order, each to `done`, so a guest holds at
# most one open transfer.
struct FetchedStream {
  # Stable name of the file across attempts at the same title (`part-003`,
  # `cover`): 1 to `maxFetchKeyBytes` of `[a-z0-9-]`, unique in the list,
  # never a path, and not a name Windows keeps for a device (`con`, `prn`,
  # `aux`, `nul`, `com0`-`com9`, `lpt0`-`lpt9`). The host names its own
  # files and refuses the whole reply on a bad or repeated key.
  key @0 :Text;
  # What the file is to the edition.
  role @1 :FetchedFileRole;
  # MIME type when the guest knows it (`audio/mp4`, `application/epub+zip`,
  # `image/jpeg`); the host sniffs the file either way.
  contentType @2 :Text $optional;
  # Part title (disc or chapter label), for a `part`.
  title @3 :Text $optional;
  # Playing time of the file in milliseconds, for audio, when known.
  durationMs @4 :UInt64 $optional;
  # Total length of the file in bytes, when known. The host refuses a file
  # larger than its remaining scratch budget before reading it, and treats
  # a body that ends short of it as a retryable failure.
  size @5 :UInt64 $optional;
  # Byte offset of the file where `body` begins: `0`, or the offset the
  # host asked for in `FetchTitleParams.resume`. The host refuses any other
  # value; `0` for a file it asked to resume restarts that file.
  startOffset @6 :UInt64;
  # The file's bytes from `startOffset` to the end. Lazy: the guest starts
  # the transfer on the first `pull`.
  body @7 :ByteSource;
  # Version of the file at the store (an ETag, a Last-Modified value, or a
  # guest-chosen token), at most `maxFetchValidatorBytes`; empty when
  # unknown. Echoed in the next attempt's `FetchResume.validator`. Without
  # one, the host resumes only when `size` matches the earlier attempt's.
  validator @8 :Text $optional;
}

# Plain (DRM-free) fetch result. Sources always return decrypted media; DRM
# guests decrypt before responding.
struct PlainFetch {
  # Carrier of what was fetched. Must be one of the storefront's declared
  # `MediaSupport.fetches`; `unspecified` is refused.
  mediaKind @0 :MediaKind;
  # The title's files, streamed: the edition's ordered `part`s or one
  # `whole` file, plus an optional `cover` and the other single files of
  # `FetchedFileRole`, at most `maxFetchedFiles`.
  files @1 :List(FetchedStream);
  # Chapter markers; empty when unknown.
  chapters @2 :List(ChapterMarker);
  # Retired: hosts ignore it and never fetch an address a guest names. Hand
  # the PDF back as a `companionPdf` file.
  pdfUrl @3 :Text $optional;
  # The account's credentials as the guest holds them after refreshing them
  # during the fetch, as in `ScanPage.refreshedCredentials`. Empty when
  # nothing changed.
  refreshedCredentials @4 :Data $optional;
  # What `chapters` marks. The host ranks literary chapters above track
  # boundaries when it decides an edition's chapters.
  chapterKind @5 :ChapterKind;
  # Milliseconds of the store's own timeline cut from the start of these
  # files (a brand intro the guest trimmed); 0 when nothing was cut. The
  # host adds it to a position on the files before it sends the position
  # to the store, and takes it off a position the store reports.
  leadInCutMs @6 :UInt64 $optional;
  # Milliseconds of the store's own timeline cut from the end of these
  # files (a brand outro the guest trimmed); 0 when nothing was cut.
  tailCutMs @7 :UInt64 $optional;
}

# Result union of `ContentSource.fetchTitle`.
struct FetchTitleReply {
  union {
    # Success: plain media streams.
    ok @0 :PlainFetch;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Universal database cell/parameter domain. Engine-native arrays, enums,
# unsigned integers, and JSON text sentinels are not baseline ABI values.
enum DbType {
  # Type not known (typed NULL of unknown domain).
  unspecified @0;
  # Boolean.
  bool @1;
  # Signed 64-bit integer.
  int64 @2;
  # IEEE-754 double.
  float64 @3;
  # UTF-8 text.
  text @4;
  # Raw bytes.
  bytes @5;
}

# One typed SQL cell or bind parameter.
struct DbValue {
  union {
    # SQL NULL with its declared type.
    null @0 :DbType;
    # Boolean.
    boolean @1 :Bool;
    # Signed 64-bit integer.
    int64 @2 :Int64;
    # IEEE-754 double.
    float64 @3 :Float64;
    # UTF-8 text.
    text @4 :Text;
    # Raw bytes.
    bytes @5 :Data;
  }
}

# Result column descriptor.
struct DbColumn {
  # Column name as projected.
  name @0 :Text;
  # Declared or inferred column type.
  dbType @1 :DbType;
}

# One result row.
struct DbRow {
  # Cells in `columns` order.
  values @0 :List(DbValue);
}

# How the host classifies a statement for result handling.
enum DbStatementKind {
  # Mutation without result rows.
  execute @0;
  # Query producing rows.
  select @1;
  # Mutation with `RETURNING` rows.
  returning @2;
}

# Which part of a statement's outcome the caller wants back.
enum DbResultSelection {
  # Return nothing.
  discard @0;
  # Return only `rowsAffected`.
  affectedRows @1;
  # Return rows and columns.
  rows @2;
}

# One guest statement in an `ExecuteRequest`.
struct DbStatement {
  # BookclerkSQL text; at most `maxScalarBytes`.
  sql @0 :Text;
  # Positional bind values.
  parameters @1 :List(DbValue);
  # Statement classification.
  kind @2 :DbStatementKind;
  # Row cap for queries; `0` means adapter default.
  maxRows @3 :UInt32;
  # Which outcome parts to return.
  resultSelection @4 :DbResultSelection;
  # Execute-many: when non-empty the statement runs once per set, in order,
  # inside the batch's transaction, and `parameters` must be empty. Each set
  # binds the statement's placeholders the way `parameters` would. Only
  # `execute` and `returning` statements take sets. The result sums
  # `rowsAffected` and concatenates returned rows in set order. At most
  # `maxParameterSets` sets.
  parameterSets @5 :List(DbParameterSet);
}

# One row of binds for an execute-many statement (`parameterSets`).
struct DbParameterSet {
  # Positional bind values, one per placeholder.
  values @0 :List(DbValue);
}

# Guest statement batch for `GuestDatabase.execute`; runs atomically.
struct ExecuteRequest {
  # Caller-chosen idempotency key.
  operationId @0 :Text;
  # SHA-256 hex of the idempotency-relevant request; empty when omitted.
  requestHash @1 :Text;
  # Statements in execution order; at most `maxStatements`.
  statements @2 :List(DbStatement);
  # Deadline hint; `0` means none.
  deadlineUnixMs @3 :UInt64;
}

# Host → adapter execute. GuestDatabase stays ExecuteRequest-only.
enum IsolationReq {
  # All statements in one transaction.
  atomicBatch @0;
  # Run inside a savepoint of an enclosing transaction.
  nestedSavepoint @1;
  # One stable read snapshot for the whole batch.
  consistentSnapshot @2;
}

# Resolved BookclerkSQL column type after type checking.
enum ResolvedSqlType {
  # INTEGER.
  integer @0;
  # REAL.
  real @1;
  # TEXT.
  text @2;
  # BLOB.
  blob @3;
  # BOOLEAN.
  boolean @4;
  # NULL literal type.
  null @5;
}

# Byte span in the exact canonical SQL string a proof is bound to.
struct SqlSpan {
  # Inclusive start byte offset.
  start @0 :UInt32;
  # Exclusive end byte offset.
  end @1 :UInt32;
}

# One TEXT expression the adapter must collate bytewise (`COLLATE "C"`).
struct TextCollateSite {
  # Identifier or string-literal span in canonical SQL.
  span @0 :SqlSpan;
}

# INTEGER `+` `-` `*` `abs` site lowered to overflow -> NULL.
enum IntegerArithKind {
  # `lhs + rhs`.
  add @0;
  # `lhs - rhs`.
  sub @1;
  # `lhs * rhs`.
  mul @2;
  # `abs(arg)` (`lhs` is the argument span).
  abs @3;
}

# One INTEGER arithmetic expression that must not wrap or error on overflow.
struct IntegerArithSite {
  # Full expression span (`a + b` or `abs(n)`).
  full @0 :SqlSpan;
  # Left operand (or `abs` argument).
  lhs @1 :SqlSpan;
  # Right operand (`abs` repeats `lhs`).
  rhs @2 :SqlSpan;
  # Operator.
  kind @3 :IntegerArithKind;
}

# Physical table/column access used for authorization.
struct PhysicalAccess {
  # Physical table name.
  table @0 :Text;
  # Empty = table presence only; "*" = projection wildcard.
  column @1 :Text;
}

# Destination assignment `lhs = rhs` (INSERT, UPDATE, ...).
struct ResolvedAssignment {
  # Target table.
  table @0 :Text;
  # Target column.
  column @1 :Text;
  # Declared column type.
  dest @2 :ResolvedSqlType;
  # Resolved type of the assigned expression.
  source @3 :ResolvedSqlType;
}

# Column name paired with its resolved type.
struct NamedSqlType {
  # Column name.
  name @0 :Text;
  # Resolved type.
  sqlType @1 :ResolvedSqlType;
}

# `REFERENCES` target of one column.
struct ColumnReference {
  # Referenced table.
  refTable @0 :Text;
  # Referenced columns.
  refColumns @1 :List(Text);
}

# Per-column `REFERENCES` slot in `CreateTableSchema`.
struct OptionalColumnReference {
  union {
    # Column has no reference.
    none @0 :Void;
    # Column references another table.
    some @1 :ColumnReference;
  }
}

# Table-level `FOREIGN KEY` constraint.
struct ForeignKeyConstraint {
  # Local columns.
  columns @0 :List(Text);
  # Referenced table.
  refTable @1 :Text;
  # Referenced columns.
  refColumns @2 :List(Text);
}

# One table-level constraint.
struct TableConstraint {
  union {
    # `PRIMARY KEY (...)` columns.
    primaryKey @0 :List(Text);
    # `UNIQUE (...)` columns.
    unique @1 :List(Text);
    # `CHECK (...)` expression text.
    check @2 :Text;
    # `FOREIGN KEY (...) REFERENCES ...`.
    foreignKey @3 :ForeignKeyConstraint;
  }
}

# Parsed `CREATE TABLE` (canonical SQL v1). Per-column lists align with `columns`.
struct CreateTableSchema {
  # Table name.
  table @0 :Text;
  # Columns with resolved types, in order.
  columns @1 :List(NamedSqlType);
  # `INTEGER PRIMARY KEY AUTOINCREMENT` column; empty when none.
  identityColumn @2 :Text;
  # Per-column NOT NULL flags.
  columnNotNull @3 :List(Bool);
  # Per-column UNIQUE flags.
  columnUnique @4 :List(Bool);
  # Per-column PRIMARY KEY flags.
  columnPrimaryKey @5 :List(Bool);
  # Per-column DEFAULT expression text; empty when none.
  columnDefaults @6 :List(Text);
  # Per-column CHECK expression text; empty when none.
  columnChecks @7 :List(Text);
  # Per-column REFERENCES targets.
  columnReferences @8 :List(OptionalColumnReference);
  # Table-level constraints, in order.
  tableConstraints @9 :List(TableConstraint);
}

# `CREATE TABLE` action with its durable fingerprint.
struct SchemaCreate {
  # Parsed table schema.
  schema @0 :CreateTableSchema;
  # Structured schema fingerprint (hex SHA-256).
  fingerprint @1 :Text;
  # True when the catalog already holds this exact fingerprint.
  noop @2 :Bool;
}

# CREATE/DROP action recorded on a proof.
struct SchemaAction {
  union {
    # Not DDL.
    none @0 :Void;
    # `CREATE TABLE`.
    create @1 :SchemaCreate;
    # `DROP TABLE` of the named table.
    drop @2 :Text;
  }
}

# Host-produced typed proof bound to one exact canonical statement.
struct ResolvedStatement {
  # SHA-256 hex of the exact canonical SQL this proof claims.
  statementHash @0 :Text;
  # SELECT / RETURNING / VALUES output columns in order.
  outputColumns @1 :List(NamedSqlType);
  # Physical tables/columns referenced (authorization).
  physicalAccesses @2 :List(PhysicalAccess);
  # Mutation destination assignments.
  assignments @3 :List(ResolvedAssignment);
  # TEXT expression spans needing bytewise collation.
  textCollateSites @4 :List(TextCollateSite);
  # INTEGER overflow sites (`+` `-` `*` `abs`).
  integerArithSites @5 :List(IntegerArithSite);
  # Function names invoked (folded), for authorization.
  functions @6 :List(Text);
  # DDL action + fingerprint.
  schemaAction @7 :SchemaAction;
}

# Replay receipt the host asks the adapter to persist with the batch.
struct AdapterReceipt {
  # Guest statement count inside the receipt wrap (excluding host prune/select).
  guestLen @0 :UInt32;
  # Guest `requestHash` compared on replay.
  guestHash @1 :Text;
}

# One host-lowered statement with its proof.
struct AdapterStatement {
  # Canonical SQL text.
  sql @0 :Text;
  # Positional bind values.
  parameters @1 :List(DbValue);
  # Statement classification.
  kind @2 :DbStatementKind;
  # Row cap for queries; `0` means adapter default.
  maxRows @3 :UInt32;
  # Which outcome parts to return.
  resultSelection @4 :DbResultSelection;
  # Typed proof bound to `sql`.
  proof @5 :ResolvedStatement;
  # Execute-many bind sets, as `DbStatement.parameterSets`. The proof covers
  # every set: each set binds the same type at each position, or NULL.
  parameterSets @6 :List(DbParameterSet);
}

# Host -> adapter batch: proven statements plus isolation and receipt.
struct AdapterExecuteRequest {
  # Host-chosen idempotency key.
  operationId @0 :Text;
  # SHA-256 hex of the idempotency-relevant request.
  requestHash @1 :Text;
  # Statements in execution order.
  statements @2 :List(AdapterStatement);
  # Deadline hint; `0` means none.
  deadlineUnixMs @3 :UInt64;
  # Transaction isolation the adapter must realize.
  isolation @4 :IsolationReq;
  # Replay receipt to persist; zero/empty when not required.
  receipt @5 :AdapterReceipt;
  # Wake-up hints to publish when this request's transaction commits. Sent
  # only to a session that advertises `nativeSubscriptions`; an adapter
  # that does not advertise it ignores them. At most
  # `maxCommitNoticesPerRequest` entries.
  commitNotices @6 :List(DbCommitNotice);
  # Named, transaction-scoped locks the adapter takes before the request's
  # first statement and holds until its transaction ends (the request's own
  # transaction, or the open transaction an `executeOnHandle` runs in). The
  # adapter takes them in one fixed order, ascending by engine lock key, so
  # the locks of one request never wait on each other in a cycle. A handle
  # keeps the locks its earlier requests took, so handles that take locks
  # over several requests can still deadlock.
  # A wait is bounded by the request's deadline; a deadlock is a confirmed
  # abort (`transactionAborted`). A lock gives exclusion only: it never
  # refreshes a snapshot the transaction already took. Every adapter honours
  # them: one with `nativeTransactionLocks` maps each name to an engine lock,
  # and a single-writer engine meets them with its writer lock. Refused with
  # `invalidParams` on a read view or snapshot. Each name is 1 to
  # `maxTxnLockNameBytes` bytes of `a`-`z`, `0`-`9`, `_`, `-`, `.` and `:`,
  # starting with a letter; at most `maxTxnLocksPerRequest` names, no
  # repeats. Host requests only: guest batches carry none.
  locks @7 :List(Text);
  # Zero-based indexes of `statements` that are skip-locked claims. Each is
  # an `UPDATE` of one table whose `WHERE` starts with
  # `<column> IN (SELECT <column> FROM <same table> ...)`: the subquery
  # chooses candidates and the update claims them in one statement. An
  # adapter with `skipLockedClaims` makes the subquery pass over rows another
  # open transaction holds (PostgreSQL `FOR UPDATE SKIP LOCKED`) instead of
  # waiting for them; any other adapter runs the statement as written, which
  # is still one atomic choose-and-claim. A claim may therefore find nothing
  # while a held candidate's holder is still deciding; the caller tries
  # again later. Each index is below the statement count, no repeats, at
  # most `maxTxnLocksPerRequest` entries.
  skipLockedStatements @8 :List(UInt32);
}

# One post-commit wake-up hint carried by an `AdapterExecuteRequest`.
#
# The adapter publishes `channel` to every subscriber of this unit when the
# request's transaction commits, and only if at least one of `statements`
# changed a row. Nothing is published for a transaction that rolls back.
# Subscribers of one channel see one hint per commit at most, and hints
# from one commit may fold together; they are never a message log.
struct DbCommitNotice {
  # Channel name: 1 to 32 bytes of `a`-`z`, `0`-`9` and `_`, starting with a
  # letter. The adapter maps it to an engine channel of its own.
  channel @0 :Text;
  # Zero-based indexes into the request's `statements` whose changed rows
  # fire the hint. Each index is below the statement count.
  statements @1 :List(UInt32);
}

# Success payload of `AdapterDatabaseSession.subscribe`.
struct DbSubscription {
  # Opaque adapter-chosen id, valid only on the session that opened it.
  id @0 :Text;
}

# Result union of `AdapterDatabaseSession.subscribe`.
struct DbSubscriptionReply {
  union {
    # Success: the subscription, already listening.
    ok @0 :DbSubscription;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Success payload of `AdapterDatabaseSession.awaitNotifications`.
struct DbNotifications {
  # Subscribed channels published by another process's commit since the
  # previous answer, each at most once, in any order. Empty when the wait
  # ended with nothing to report.
  channels @0 :List(Text);
  # True when the adapter may have missed hints since the previous answer
  # (its listener connection was lost and has been re-established). The
  # subscriber then re-reads everything it waits on, as at start.
  resynced @1 :Bool;
}

# Result union of `AdapterDatabaseSession.awaitNotifications`.
struct DbNotificationsReply {
  union {
    # Success: hints since the previous answer.
    ok @0 :DbNotifications;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Outcome of one statement.
struct StatementResult {
  # Result rows (empty unless `rows` selected).
  rows @0 :List(DbRow);
  # Result column descriptors.
  columns @1 :List(DbColumn);
  # Rows changed by a mutation.
  rowsAffected @2 :UInt64;
}

# Engine timing on `ExecuteReply`.
struct DbTiming {
  # Monotonic duration of this handler attempt (microseconds).
  attemptElapsedUs @0 :UInt64;
  # Engine-reported SQL/transaction time when available (`0` = omitted).
  dbExecutionUs @1 :UInt64;
  # How `dbExecutionUs` was measured.
  dbTimingSource @2 :Text;
}

# Success payload of `execute`.
struct ExecuteReply {
  # Echo of the request `operationId`.
  operationId @0 :Text;
  # Per-statement results in request order.
  statements @1 :List(StatementResult);
  # Engine timing.
  timing @2 :DbTiming;
}

# Result union of `execute`.
struct ExecuteResultReply {
  union {
    # Success: statement results.
    ok @0 :ExecuteReply;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# First frame of a streamed execute reply: what the reply is about.
struct ExecuteStreamHead {
  # Echo of the request `operationId`.
  operationId @0 :Text;
  # Number of `statement` frames that follow, one per request statement.
  statementCount @1 :UInt32;
}

# Opens one statement result inside a streamed execute reply. Its rows, if
# any, follow in `rows` frames until the next `statement`, `end` or `err`.
struct ExecuteStreamStatement {
  # Request statement index, `0`-based and increasing by one per frame.
  index @0 :UInt32;
  # Result column descriptors.
  columns @1 :List(DbColumn);
  # Rows changed by a mutation.
  rowsAffected @2 :UInt64;
}

# One frame of a streamed execute reply (`executeStreamed`). Frames are
# consecutive unpacked single-segment Cap'n Proto messages, each at most
# `maxScalarBytes` unless it carries one row that alone exceeds it. The
# sequence is `head`, then for each statement `statement` followed by its
# `rows` frames in order, then `end`; `err` ends the sequence early.
struct ExecuteStreamFrame {
  union {
    # First frame.
    head @0 :ExecuteStreamHead;
    # Opens the next statement result.
    statement @1 :ExecuteStreamStatement;
    # Rows of the open statement, in order.
    rows @2 :List(DbRow);
    # Last frame: the batch committed; engine timing.
    end @3 :DbTiming;
    # Last frame: the batch failed; `code` is a `PluginErrorCode` wire string.
    err @4 :PluginError;
  }
}

# Result union of `executeStreamed`. The frames (`ExecuteStreamFrame`) travel
# inline when they fit one scalar, otherwise as a transferred byte stream in
# `maxStreamWindowBytes` windows. The adapter counts the reply against
# `maxStreamedResultBytes` and `maxStreamedResultRows` before it commits, so
# results still fail closed and are never truncated.
struct ExecuteStreamReply {
  union {
    # Success: every frame, concatenated, at most `maxScalarBytes`.
    inline @0 :Data;
    # Success: the frames as a byte stream.
    stream @1 :ByteSource;
    # Typed failure before any frame; `code` is a `PluginErrorCode` wire string.
    err @2 :PluginError;
  }
}

# Semantic SQL-contract advertisement. Diagnostic engine identity is not
# part of the capability plane — see `DbBootstrap`.
struct DbCapabilities {
  # Bookclerk SQL contract version.
  sqlContractVersion @0 :UInt32;
  # Guest can run a bounded statement list as one SQL transaction.
  atomicBatch @1 :Bool;
  # Guest SQL supports `RETURNING`.
  returning @2 :Bool;
  # Guest reports `rowsAffected`.
  affectedRows @3 :Bool;
  # Guest versions schema with a `bookclerk_schema_migrations` table.
  schemaMigrations @4 :Bool;
  # Guest honors RPC/session cancellation.
  cancellation @5 :Bool;
  # Guest can fill `DbTiming.dbExecutionUs`. Not a host connect minimum.
  timing @6 :Bool;
  # Maximum bound parameters per statement.
  maxBinds @7 :UInt32;
  # Maximum statements in one atomic batch.
  maxStatements @8 :UInt32;
  # Maximum rows a query statement may return.
  maxResultRows @9 :UInt32;
  # Maximum UTF-8 bytes of SQL plus binds per statement.
  maxPayloadBytes @10 :UInt32;
  # Maximum encoded bytes of one statement's result rows.
  maxResultBytes @11 :UInt32;
  # Maximum UTF-8 / blob bytes of one result cell.
  maxCellBytes @12 :UInt32;
  # Maximum encoded bytes of one `ExecuteRequest`.
  maxRequestBytes @13 :UInt32;
  # Maximum encoded bytes of one `ExecuteReply`.
  maxAtomicResultBytes @14 :UInt32;
  # Append-only. Adapter can open additional isolated sessions
  # for plugin-owned database bindings (per-binding file / schema / database).
  pluginDatabases @15 :Bool;
  # Maximum arguments in one physical function call after adapter hiding
  # (nested min / max / coalesce). Portable json_object is already ≤ 32
  # arguments (16 pairs). `0` is unspecified.
  maxFunctionArgs @16 :UInt32;
  # Maximum columns in one CREATE TABLE / result row. `0` is unspecified.
  maxSchemaColumns @17 :UInt32;
  # Maximum UTF-8 bytes of a BookclerkSQL LIKE pattern value (literals and
  # TEXT binds). Adapters that expand LIKE into GLOB must advertise a
  # conservative value that still fits the physical pattern cap. `0` is
  # unspecified.
  maxPatternBytes @18 :UInt32;
  # Retired in BookclerkSQL v2: hosts no longer read it, and adapters send
  # `0`. It bounded the lowered SQL of an engine with a physical
  # statement-length cap. The ordinal stays reserved.
  maxLoweredStatementBytes @19 :UInt32;
  # Adapter can expose one stable logical database state while the host
  # reads schema, rows, and identity.
  consistentBackupRead @20 :Bool;
  # Adapter can destructively replace one logical database unit so an
  # ordinary restore failure does not leave that unit partially replaced.
  atomicUnitRestore @21 :Bool;
  # Maximum encoded bytes of one `ExecuteReply` answered through
  # `executeStreamed` (the sum of its frames' statement results). `0` means
  # the adapter does not stream and callers stay under the inline caps.
  # When set it is at least `maxAtomicResultBytes`.
  maxStreamedResultBytes @22 :UInt32;
  # Maximum rows one statement may return through `executeStreamed`. `0`
  # means the adapter does not stream. When set it is at least
  # `maxResultRows`.
  maxStreamedResultRows @23 :UInt32;
  # The session publishes `commitNotices` when their transaction commits and
  # serves `subscribe` / `awaitNotifications` / `unsubscribe` (post-commit
  # wake-up hints across processes, such as PostgreSQL `LISTEN`/`NOTIFY`).
  # Hints never replace reading the database: a subscriber still re-reads on
  # start, on `resynced` and on a slow safety sweep.
  nativeSubscriptions @24 :Bool;
  # Most snapshot and transaction handles one `AdapterDatabaseSession` may
  # hold open at once (`openSnapshot`, `beginTransaction`). `0` means the
  # adapter offers no handles; a BookclerkSQL v2 adapter offers at least 2.
  maxSessionHandles @25 :UInt32;
  # Longest lifetime, in milliseconds, `beginTransaction` accepts. A request
  # for more is clamped to it. `0` means the adapter offers no read-write
  # transactions.
  maxTransactionMillis @26 :UInt32;
  # Longest lifetime, in milliseconds, `openSnapshot` accepts. A request for
  # more is clamped to it. `0` means the adapter offers no snapshots.
  maxSnapshotMillis @27 :UInt32;
  # Most snapshot and transaction handles open at once across every session
  # of this adapter process. A begin past it waits for one to close, within
  # the begin's lifetime, then fails with `unavailable`. `0` means the
  # adapter offers no handles.
  maxAdapterHandles @28 :UInt32;
  # Most parameter sets one execute-many statement may carry
  # (`DbStatement.parameterSets`). `0` means the adapter takes no
  # execute-many statements. Each set is still held to `maxBinds` and
  # `maxPayloadBytes`, and the whole request to `maxRequestBytes`.
  maxParameterSets @29 :UInt32;
  # The adapter lowers a qualifying execute-many `INSERT` to fewer physical
  # statements (multi-row `INSERT`) instead of one per set. Results are the
  # same either way; this only advertises the acceleration.
  bulkInsert @30 :Bool;
  # The adapter maps `AdapterExecuteRequest.locks` to engine locks
  # (PostgreSQL `pg_advisory_xact_lock`), so transactions that name
  # different locks still write at the same time. Without it the adapter
  # meets every lock with its single writer lock. Locks are honoured either
  # way; this only advertises how.
  nativeTransactionLocks @31 :Bool;
  # The adapter lowers `AdapterExecuteRequest.skipLockedStatements` so a
  # claim passes over candidates another transaction holds (PostgreSQL
  # `FOR UPDATE SKIP LOCKED`). Without it the claim runs as written, under
  # the engine's own row or writer locks. Results are correct either way;
  # this only advertises the optimization.
  skipLockedClaims @32 :Bool;
}

# Result union of `AdapterDatabaseSession.bootstrap`.
struct DbBootstrapReply {
  union {
    # Success: bootstrap metadata.
    ok @0 :DbBootstrap;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Bootstrap-only diagnostic metadata (not a capability).
struct DbBootstrap {
  # Diagnostic physical engine name. Hosts must not admit or generate SQL
  # from this value. Any string is valid.
  engine @0 :Text;
}

# Result union of `AdapterDatabaseSession.capabilities`.
struct DbCapabilitiesReply {
  union {
    # Success: capability advertisement.
    ok @0 :DbCapabilities;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# `databaseAdapter` entrypoint (`Entrypoints.databaseAdapter`).
interface Database {
  # Open one adapter session (capability negotiation + typed execute).
  openSession @0 () -> (result :AdapterSessionReply);
  # Physically drop one provisioned binding unit (`unitRef` is adapter-owned).
  dropUnit @1 (
      unitRef :Text  # Adapter-native unit (sqlite path or postgres database).
  ) -> (result :EmptyReply);
}

# Adapter-private identity high-water (sqlite_sequence / bookclerk_identity).
# Column names live in the canonical backup schema, not this catalog.
struct IdentityHighWater {
  # Table whose identity column the mark belongs to.
  table @0 :Text;
  # Highest generated or stored value that must not be reused.
  last @1 :Int64;
}

# Result union of `AdapterDatabaseSession.exportIdentity`.
struct IdentityExportReply {
  union {
    # Success: identity high-water rows.
    ok @0 :List(IdentityHighWater);
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Handle to an adapter-held read view, snapshot, transaction or staged unit,
# from `AdapterDatabaseSession.openReadView` / `openSnapshot` /
# `beginTransaction` / `openStagedUnit`.
struct DbUnitHandle {
  # Opaque, unguessable adapter-chosen id, valid only on the session that
  # opened it and only while the handle is open. 1 to 128 bytes of ASCII
  # letters, digits, `-`, `_`, `.` or `:`; the host refuses any other id.
  id @0 :Text;
  # Staged units only: true when `commitStagedUnit` replaces the live unit
  # under its existing identity; false when it answers a new `unitRef` the
  # host must rebind to. Always false for read views, snapshots and
  # transactions.
  replacesInPlace @1 :Bool;
}

# Result union of `AdapterDatabaseSession.openReadView` / `openSnapshot` /
# `beginTransaction` / `openStagedUnit`.
struct DbUnitHandleReply {
  union {
    # Success: the opened handle.
    ok @0 :DbUnitHandle;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Outcome of `AdapterDatabaseSession.commitStagedUnit`.
struct StagedUnitCommit {
  # Empty when the staged unit replaced the live unit in place; otherwise the
  # adapter-native identity of the new unit (the old one is left untouched
  # for the host to drop after it rebinds).
  unitRef @0 :Text;
}

# Result union of `AdapterDatabaseSession.commitStagedUnit`.
struct StagedUnitCommitReply {
  union {
    # Success: where the restored unit now lives.
    ok @0 :StagedUnitCommit;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Result union of `AdapterDatabaseSession.listUserRelations`.
struct UserRelationsReply {
  union {
    # Success: user relation names.
    ok @0 :List(Text);
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Host ↔ database adapter plugin. Capability negotiation + typed execute only.
interface AdapterDatabaseSession {
  # Semantic SQL-contract advertisement for this session.
  capabilities @0 () -> (result :DbCapabilitiesReply);
  # Canonical SQL + required structured proofs (not JSON).
  execute @1 (
      request :AdapterExecuteRequest  # Proven statements plus isolation and receipt.
  ) -> (result :ExecuteResultReply);
  # Release the session; further calls fail.
  close @2 () -> (result :EmptyReply);
  # Bootstrap-only SeaORM proxy metadata (not part of DbCapabilities).
  bootstrap @3 () -> (result :DbBootstrapReply);
  # Snapshot/identity/restore primitives (not a SQL dialect API).
  exportIdentity @4 () -> (result :IdentityExportReply);
  # Restore identity high-water marks captured by `exportIdentity`.
  importIdentity @5 (
      rows :List(IdentityHighWater)  # High-water rows to apply.
  ) -> (result :EmptyReply);
  # Names of user relations present in the logical database unit.
  listUserRelations @6 () -> (result :UserRelationsReply);
  # Enter restore mode for one logical unit (`atomicUnitRestore`).
  prepareUnitRestore @7 () -> (result :EmptyReply);
  # Drop the named user relations during restore.
  dropUserRelations @8 (
      names :List(Text)  # Relation names from `listUserRelations`.
  ) -> (result :EmptyReply);
  # Verify constraints hold after restore rows were written.
  assertRestoreConstraints @9 () -> (result :EmptyReply);
  # `execute` whose reply is framed (`ExecuteStreamFrame`) and counted against
  # `maxStreamedResultBytes` / `maxStreamedResultRows` instead of the inline
  # caps. One transaction, one snapshot; `unsupported` when the adapter
  # advertises no streamed budget.
  executeStreamed @10 (
      request :AdapterExecuteRequest  # Proven statements plus isolation and receipt.
  ) -> (result :ExecuteStreamReply);
  # Open one consistent, read-only view of this unit for backup capture.
  # Every read through `executeOnHandle` and `exportHandleIdentity` sees the
  # same point in time; the adapter realizes it its own way (a read
  # transaction, an exported copy). `unsupported` unless the adapter
  # advertises `consistentBackupRead`.
  openReadView @11 () -> (result :DbUnitHandleReply);
  # Open a fresh, empty staging unit beside the live one for restore. Writes
  # through `executeOnHandle` land only in the staging unit until
  # `commitStagedUnit`; the live unit is untouched until then. `unsupported`
  # unless the adapter advertises `atomicUnitRestore`.
  openStagedUnit @12 () -> (result :DbUnitHandleReply);
  # Run one atomic batch on a read view or snapshot (reads only), inside an
  # open transaction (no commit of its own), or on a staged unit.
  executeOnHandle @13 (
      handle :Text,  # `DbUnitHandle.id` from this session.
      request :AdapterExecuteRequest  # Proven statements plus isolation and receipt.
  ) -> (result :ExecuteResultReply);
  # Identity high-water marks as the handle sees them.
  exportHandleIdentity @14 (
      handle :Text  # `DbUnitHandle.id` from this session.
  ) -> (result :IdentityExportReply);
  # Apply identity high-water marks to a staged unit.
  importHandleIdentity @15 (
      handle :Text,  # Staged `DbUnitHandle.id` from this session.
      rows :List(IdentityHighWater)  # High-water rows to apply.
  ) -> (result :EmptyReply);
  # Fail unless every constraint of the staged unit holds.
  assertHandleConstraints @16 (
      handle :Text  # Staged `DbUnitHandle.id` from this session.
  ) -> (result :EmptyReply);
  # Atomically make the staged unit the live unit: afterwards either the
  # whole restored unit is live or the old one still is. Closes the handle.
  commitStagedUnit @17 (
      handle :Text  # Staged `DbUnitHandle.id` from this session.
  ) -> (result :StagedUnitCommitReply);
  # Release a read view, a snapshot or a transaction (rolling it back), or
  # discard an uncommitted staged unit. Unknown or already-closed handles
  # are success.
  closeHandle @18 (
      handle :Text  # `DbUnitHandle.id` from this session.
  ) -> (result :EmptyReply);
  # Start listening for commit hints on `channels` of this unit. Answers
  # once the listener is active, so a subscriber that reads the database
  # after this returns misses no commit that follows its read. `unsupported`
  # unless the session advertises `nativeSubscriptions`.
  subscribe @19 (
      channels :List(Text)  # 1 to `maxSubscriptionChannels` channel names.
  ) -> (result :DbSubscriptionReply);
  # Wait up to `waitMs` (at most `maxNotificationWaitMs`) for hints on a
  # subscription, answering at once when some are pending. Hints that arrive
  # between two calls fold into the next answer. One call at a time per
  # subscription.
  awaitNotifications @20 (
      subscription :Text,  # `DbSubscription.id` from this session.
      waitMs :UInt32  # Longest wait in milliseconds; `0` answers at once.
  ) -> (result :DbNotificationsReply);
  # Stop a subscription. Unknown or already-stopped ids are success.
  unsubscribe @21 (
      subscription :Text  # `DbSubscription.id` from this session.
  ) -> (result :EmptyReply);
  # Open a read-only snapshot: every batch through `executeOnHandle` sees
  # the one point in time fixed before this call returns, and anything but
  # a `SELECT` is refused. The adapter ends the snapshot itself when its
  # lifetime passes. `unsupported` when `maxSnapshotMillis` is `0`;
  # `unavailable` when the session or adapter handle budget stays full.
  openSnapshot @22 (
      lifetimeMillis :UInt32  # Requested lifetime; `0` means 30 s; clamped to `maxSnapshotMillis`.
  ) -> (result :DbUnitHandleReply);
  # Begin a serializable read-write transaction pinned to one connection.
  # Batches through `executeOnHandle` run in order inside it; nothing is
  # visible to others until `commitTransaction`. When the lifetime passes
  # before commit is sent, the adapter cancels running work, rolls back and
  # refuses further calls (a commit already sent may still finish after the
  # lifetime, so elapsed time alone does not prove a rollback).
  # `unsupported` when `maxTransactionMillis` is `0`; `unavailable` or
  # `deadline_exceeded` when no connection or writer frees up within the
  # lifetime.
  beginTransaction @23 (
      lifetimeMillis :UInt32,  # Requested lifetime; `0` means 2 s; clamped to `maxTransactionMillis`.
      label :Text  # Host operation name, for the adapter's logs only.
  ) -> (result :DbUnitHandleReply);
  # Commit a transaction and close its handle. `ok` means committed;
  # `outcome_unknown` means commit was sent without confirmation (also an
  # absent result or an error whose code is not an ABI error code);
  # `transaction_aborted` means a retryable confirmed rollback; any other
  # ABI error code means a confirmed rollback of this commit. A handle the adapter no longer holds answers
  # `not_found`, which says nothing about an earlier commit of that handle
  # (its reply may have been lost after the engine committed), so it never
  # resolves an earlier `outcome_unknown`: the caller reconciles that from
  # its own receipt.
  commitTransaction @24 (
      handle :Text  # Transaction `DbUnitHandle.id` from this session.
  ) -> (result :EmptyReply);
  # Roll a transaction back and close its handle. An unknown, expired or
  # already-closed transaction is success.
  rollbackTransaction @25 (
      handle :Text  # Transaction `DbUnitHandle.id` from this session.
  ) -> (result :EmptyReply);
}

# Host-granted SQL for job plugin authors. SDK `DatabaseBinding` mirrors the
# Cloudflare Workers D1 surface (`prepare`/`bind`/`run`/`first`/`all`/`raw`,
# `batch`, `exec`) over this typed `execute` transport; wire types stay Cap'n
# `ExecuteRequest`/`ExecuteReply`.
interface GuestDatabase {
  # Run one typed statement batch.
  execute @0 (
      request :ExecuteRequest  # Statements, binds, and deadline.
  ) -> (result :ExecuteResultReply);
  # Release the session; further calls fail.
  close @1 () -> (result :EmptyReply);
  # Negotiated limits of this session, so guests size requests and reads
  # before sending instead of discovering caps from errors.
  limits @2 () -> (result :DbCapabilitiesReply);
  # `execute` whose reply is framed (`ExecuteStreamFrame`) and counted against
  # the session's `maxStreamedResultBytes` / `maxStreamedResultRows`, so a
  # result past the inline caps still arrives whole. `unsupported` when the
  # session advertises no streamed budget.
  executeStreamed @3 (
      request :ExecuteRequest  # Statements, binds, and deadline.
  ) -> (result :ExecuteStreamReply);
}

# One already-separated BookclerkSQL operation in a plugin-owned migration.
# `schema` is admitted DDL; `data` is admitted DML. There is no native SQL
# escape hatch.
struct PluginMigrationOp {
  union {
    # Admitted DDL statement text.
    schema @0 :Text;
    # Admitted DML statement text.
    data @1 :Text;
  }
}

# One plugin-owned migration application. `id` is an opaque plugin-chosen
# stable identity (name, UUID, timestamp-like string, or digits-as-text).
# Bookclerk assigns no order, version, or predecessor meaning to `id`.
# Registration order is the forward sequence.
struct PluginMigration {
  # Opaque plugin-chosen stable identity.
  id @0 :Text;
  # Operations in forward order; at most `maxPluginMigrationOps`.
  operations @1 :List(PluginMigrationOp);
}

# Success payload of `PluginWorker.databaseMigrations`.
struct PluginMigrationsOk {
  # At most `maxListPage` entries; aggregate id+SQL bytes at most
  # `maxPluginMigrationRegistrationBytes`; total operations at most
  # `maxPluginMigrationTotalOps`.
  migrations @0 :List(PluginMigration);
}

# Result union of `PluginWorker.databaseMigrations`.
struct PluginMigrationsReply {
  union {
    # Success: ordered migration sequence.
    ok @0 :PluginMigrationsOk;
    # Typed failure; `code` is a `PluginErrorCode` wire string.
    err @1 :PluginError;
  }
}

# Plugin bootstrap capability: the guest's root object (Workers `default`
# export analogue). `describe()` first; `open()` once per invocation.
interface PluginWorker {
  # Identity, ABI version, negotiated features, and typed capabilities.
  describe @0 () -> (result :DescribeReply);
  # Open the exported entrypoints for one invocation with host-granted
  # bindings. Entrypoints the manifest does not export are null.
  open @1 (
      invocation :Invocation,  # Host-issued invocation identity.
      bindings :Bindings  # Granted `env` bindings.
  ) -> (result :EntrypointsReply);
  # Flush and release resources before the process exits.
  shutdown @2 () -> (result :EmptyReply);
  # Complete ordered plugin-owned migration sequence for one named binding.
  # The host calls this before `open` while provisioning `[[databases]]`
  # (a binding must be migrated before any `Bindings.databases` session is
  # handed out). Empty list means the binding has no plugin-owned migrations.
  # Bounded by `maxListPage` / `maxPluginMigrationOps` /
  # `maxPluginMigrationTotalOps` / `maxScalarBytes` /
  # `maxPluginMigrationRegistrationBytes`.
  databaseMigrations @3 (
      binding :Text  # Binding name from `plugin.toml`.
  ) -> (result :PluginMigrationsReply);
}
