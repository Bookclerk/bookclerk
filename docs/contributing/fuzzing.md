# Fuzzing

This page explains how Bookclerk fuzzes its untrusted-input boundaries: the
list of boundaries and their oracles, how the fuzz targets run in CI, how
to add one, and what happens when one finds a crash.

The rule that every boundary ships with a target is in
[ADR: Untrusted-input fuzzing](../adr/untrusted-input-fuzzing.md). The rest
of CI is in [Continuous integration](ci.md).

## Rust boundaries

Coverage-guided fuzzing runs on
[ClusterFuzzLite](https://google.github.io/clusterfuzzlite/) over the
`cargo-fuzz` targets in `fuzz/`. Every untrusted-input boundary ships a
target, a seed corpus and a replay test.

This table is the boundary list. A pull request that adds or widens a
boundary extends it.

| Target                       | Boundary                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | Crate                                                                                                                                                                                                                                                                                                                                                                                                       |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `sql_parse`                  | SQL-v1 lexer, packer, grammar and TEXT admission                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-plugin-abi-sql`                                                                                                                                                                                                                                                                                                                                                                                  |
| `sql_lower`                  | Adapter lowering of canonical SQL                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-db-exec`                                                                                                                                                                                                                                                                                                                                                                                         |
| `mp4_parse`                  | ISO-BMFF parse, remux (into a second file and in place) and single-stream view of store downloads                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-mp4`                                                                                                                                                                                                                                                                                                                                                                                             |
| `audible_decrypt`            | The Audible plugin's progressive decrypt of a download: each audio track's `tenc`, auxiliary IV tables and sample tables                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `bookclerk-plugin-source-audible::decrypt_cenc_native`, `decrypt_adrm_native`                                                                                                                                                                                                                                                                                                                               |
| `audible_library_item` | One item of an Audible library answer, which the `audible` guest reads into a scanned book; the host joins authors by the ids it carries | `bookclerk-plugin-source-audible::item_to_scan_book` |
| `audible_sign_in` | The Audible sign-in form as a browser submits it to the `audible` guest, and Amazon's pages: the form the email and password are filled into, and the page that says whether they were accepted | `bookclerk-plugin-source-audible::SubmittedLogin::read`, `CredentialForm::fill`, `SignedIn::read` |
| `widevine_device` | A Widevine device file (`.wvd`) as the provisioning service answers it, which is sealed with the account and used for its later Widevine downloads; and the base64 text of an operator's own file in the plugin's `widevine_device` setting | `bookclerk-plugin-source-audible::check_wvd`, `OwnDevice::check` |
| `granted_http`               | The granted reverse channel                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-workerd::granted_http`                                                                                                                                                                                                                                                                                                                                                                           |
| `bridge_error`               | The isolate's error body when a fetched file fails to open on the bridge (`GET /fetch/stream`), or the error it recorded for a file that failed after sending bytes (`GET /fetch/stream/failure`), which keeps its code and details on the host                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-workerd::bridge_http`                                                                                                                                                                                                                                                                                                                                                                            |
| `workerd_control`            | Lines on workerd's stdout, shared with plugin isolates, that report the bridge RPC port on Windows (`--control-fd`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-workerd::control`                                                                                                                                                                                                                                                                                                                                                                                |
| `egress_policy`              | The guest egress allowlist                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-plugin-manifest::EgressPolicy`                                                                                                                                                                                                                                                                                                                                                                   |
| `egress_relay_head`          | Request heads workerd sends the launcher's egress relay (plugin code) and response heads from the servers a plugin reached                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-workerd::egress_relay`                                                                                                                                                                                                                                                                                                                                                                           |
| `egress_starttls_frames`     | Frames a plugin sends the egress relay on a STARTTLS tunnel (plugin code)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-workerd::egress_starttls`                                                                                                                                                                                                                                                                                                                                                                        |
| `egress_bridge`              | The workerd egress gate (`bridge/egress.js`) every workerd guest's `fetch()` and `connect()` goes through, run in an embedded JavaScript engine against `EgressPolicy`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-workerd` bridge                                                                                                                                                                                                                                                                                                                                                                                  |
| `plugin_manifest`            | `plugin.toml` parse, validation, derived egress and consent                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-plugin-manifest`                                                                                                                                                                                                                                                                                                                                                                                 |
| `setting_destination`        | Operator-entered values of network settings: the one destination each grants                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-plugin-manifest::derive_setting_destination`                                                                                                                                                                                                                                                                                                                                                     |
| `media_address`              | The cover, picture and sample addresses a plugin's replies name, each held to the hosts that plugin was approved for                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-plugin-manifest::MediaAddresses`                                                                                                                                                                                                                                                                                                                                                                 |
| `cron_schedule`              | `[triggers] crons` parse and fire-time search                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | `bookclerk-plugin-manifest::CronSchedule`                                                                                                                                                                                                                                                                                                                                                                   |
| `host_file_target`           | Where an operator points a requested host file instead (the consent form's "Read from" field), before the host judges the resolved path                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-plugin-manifest::HostPath::parse_target`                                                                                                                                                                                                                                                                                                                                                         |
| `genre_labels`               | Genre label paths plugins send: bounding, the stored text and its read-back, and matching against the genre vocabulary                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-plugin-abi::genre_labels`, `bookclerk-genres`                                                                                                                                                                                                                                                                                                                                                    |
| `abi_decode`                 | Every generated Cap'n Proto `read_*` codec, the database envelope decoders (execute-many requests and their `parameterSets` included), the reply helpers every payload-free guest reply and guest error goes through (`read_empty`, `read_error`), the unit-handle replies backup, restore, snapshots and transactions read (`DbUnitHandleReply`, `StagedUnitCommitReply`), `commitTransaction` answers through the commit decoder (`read_commit_reply`), checked against the outcome oracle in `fuzz/oracles/commit_reply.rs` (only a readable `ok` is a commit and only a readable error with a code is a typed abort), and the subscription replies the commit feed reads (`DbSubscriptionReply`, `DbNotificationsReply`), which must encode back to themselves, and the host's admission of a notifications answer (`DbNotifications::admit`), checked against an independent membership and uniqueness oracle | `bookclerk-plugin-abi`                                                                                                                                                                                                                                                                                                                                                                                      |
| `provision_reply`            | A plugin's answer to its guided setup (`Provisioning.provision`): the Cap'n Proto reply, then the settings JSON, credentials and summary checked against the manifest's `[provisioning] outputs` before anything is stored or sealed                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-plugin-abi::provision`                                                                                                                                                                                                                                                                                                                                                                           |
| `execute_many_admission`     | Execute-many statements a guest sends (`DbStatement.parameterSets`): the shape and bind-type template rules, the `maxParameterSets` cap and the guest SQL gate, checked against an independent restatement of the rules                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-plugin-abi::db_execute_many`, `guest_sql`                                                                                                                                                                                                                                                                                                                                                        |
| `db_stream`                  | `executeStreamed` frames an adapter sends, reassembled by the host and the SDKs under the streamed result budget. The TypeScript and Python SDK tests replay the same corpus as shared vectors against their own decoders                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-plugin-abi::ExecuteStreamDecoder`                                                                                                                                                                                                                                                                                                                                                                |
| `download_sink_key`          | The key a media downloader writes each body under, mapped to a URL slot                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-plugin-abi::download_sink_slot`                                                                                                                                                                                                                                                                                                                                                                  |
| `cover_process`              | Cover images from any public website: sniff, decode under limits, resize, re-encode                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-cover::process`                                                                                                                                                                                                                                                                                                                                                                                  |
| `cover_token`                | Cover tokens in `/api/covers` and `/api/images` paths, store-sample tokens in `/api/samples` paths, and Gravatar hashes in `/api/avatars` paths: which remote URL a route may fetch                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-cover::token`                                                                                                                                                                                                                                                                                                                                                                                    |
| `cover_wire`                 | Cover worker frames: requests the worker reads, replies the host reads                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-cover::wire`                                                                                                                                                                                                                                                                                                                                                                                     |
| `tags_read`                  | Embedded tags of media files on storage: MP4 `ilst` items, chapter tracks and the audio track's sample description, ID3v2 and ID3v1, FLAC metadata blocks, Ogg Opus and Vorbis headers and comments, Matroska and WebM elements, read by range in the tag worker                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-tags::TagReader`                                                                                                                                                                                                                                                                                                                                                                                 |
| `tags_matroska`              | Matroska and WebM files on storage: the EBML header, the seek index, audio tracks, chapter editions, tags and the attached cover, read by range in the tag worker                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-tags::TagReader`                                                                                                                                                                                                                                                                                                                                                                                 |
| `tags_wire`                  | Tag worker frames: requests the worker reads, replies the host reads                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-tags::wire`                                                                                                                                                                                                                                                                                                                                                                                      |
| `model_pack`                 | Model files in a model plugin's data directory: an embedding or speech model description (`model.json`), the token-row packs and a Whisper model's token table (`tokens.bin`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-model-pack::ModelDescription::parse`, `PackManifest::parse`, `SpeechManifest::parse`, `RowIndex::parse`, `TokenTable::parse`                                                                                                                                                                                                                                                                                                                                               |
| `sentencepiece_model`        | The embedder plugin's tokenizer: a tokenizer file (`tokenizer.spm.fb`), and the book descriptions and search queries it is given                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-sentencepiece::Tokenizer::from_bytes`, `Tokenizer::encode`                                                                                                                                                                                                                                                                                                                                        |
| `artifact_url` | The address a registry's package manifest names for its archive, and the recorded package coordinate that says whether a file on this host may be named instead | `bookclerk-plugin-catalog::check_remote_url`, `ArtifactSource::of_coordinate` |
| `package_registry` | What a registry answers about a plugin package: crates.io, npm and PyPI search and version answers, the `Cargo.toml` in a crate file, the manifest address a PyPI project names, and a static index | `bookclerk-plugin-catalog::{CargoAdapter, NpmAdapter, PypiAdapter}`, `parse_static_index` |
| `storage_naming` | What a store says of a book (title, authors, narrators, series, chapter titles) where it names the files the book is stored in | `bookclerk-acquire::storage_key_with_contexts`, `ChapterNaming` |
| `model_fetch`                | What the host parses while it downloads a model for a model plugin: the registry's token reply and the plugin package's model list (`models.json`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-plugin-catalog::parse_token_reply`, `ModelOffers::parse`                                                                                                                                                                                                                                                                                                                                         |
| `archive_extract`            | Archives people upload (ZIP, tar and gzip tar): entry names, links, sizes and compression ratios, walked by the media worker's extract job; and plugin packages, walked by the installer                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-archive::extract`                                                                                                                                                                                                                                                                                                                                                                                |
| `native_backup`              | Backups given to `bookclerk import native` (gzip tar): which names, entry types and sizes may reach the files folder                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-archive::read_backup`                                                                                                                                                                                                                                                                                                                                                                            |
| `libation_db`                | A Libation `LibationContext.db` given to `bookclerk import libation`: a SQLite file whose own schema could name views, triggers and virtual tables                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-migrate::read_libation_db`                                                                                                                                                                                                                                                                                                                                                                       |
| `archive_report`             | The media worker's extract report, read by the host: written paths, sizes and totals                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-archive::ExtractReport::validate`                                                                                                                                                                                                                                                                                                                                                                |
| `chapter_write` | M4B files the media worker writes a chapter list into (store downloads, and what a remux made of them): track ids, chapter references and chunk offsets in `moov`, and the boxes around the media | `bookclerk-media::write_audiobook_chapters` |
| `tag_fixup` | Downloaded books the media worker rewrites tags, cover and chapters in: MP4, MP3, FLAC, Ogg Opus and Matroska | `bookclerk-codecs::fixup_audiobook_sync` |
| `media_keep_codec`           | Audio parts the media worker copies into an M4B without re-encoding them (`output.keep_codec_in_m4b`): MP4 sample entries and tables, Ogg and FLAC headers and packets                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-media::package_keeping_codec`                                                                                                                                                                                                                                                                                                                                                                    |
| `media_decode`               | Audio the media worker demuxes and decodes before it encodes or repackages it: store downloads, library copies and files on storage, recognised by their bytes, never their names                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-media::decode_pcm_bytes`                                                                                                                                                                                                                                                                                                                                                                         |
| `media_job_reply`            | A media worker's reply to one job, which the host reads after the worker decoded untrusted audio or walked an untrusted archive: the kind of result, a package's or an alignment's chapters, a stream view's range, an expansion's report, and the words of a failure                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `bookclerk-media::parse_reply`                                                                                                                                                                                                                                                                                                                                                                              |
| `media_pcm_wire`             | PCM worker frames for the desktop window's player and for book samples: requests the worker reads, and the worker's whole output (byte-range requests, the stream format, samples or an encoded sample in the format it names, the end) the host reads while the worker decodes untrusted audio                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-media::pcm_wire`                                                                                                                                                                                                                                                                                                                                                                                 |
| `cache_headers`              | `If-None-Match` on image requests, which decides a `304` answer, and an image host's caching headers, which decide whether and how long a fetched image is kept                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-cover::http_cache`                                                                                                                                                                                                                                                                                                                                                                               |
| `abi_roundtrip`              | Every generated Cap'n Proto `read_*` / `write_*` codec pair                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-plugin-abi-wire`                                                                                                                                                                                                                                                                                                                                                                                 |
| `scan_page`                  | One page of a storefront's library scan: its size caps, the cursor it hands back, the account it names, the media kinds of its titles and the refreshed credentials it carries                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-plugin-abi::validate_scan_page`                                                                                                                                                                                                                                                                                                                                                                  |
| `account_permission` | The outside service a storefront's `fetchTitle` error asks an account's owner to allow, which the host stores and shows on the Accounts page | `bookclerk-plugin-abi::PluginError::needed_account_permission`, `AccountPermission::is_granted` |
| `quality_offers`             | A storefront's `qualityOffers` reply: how many titles it answers, the stream bounds of each offer and the refreshed credentials it carries                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-plugin-abi::validate_quality_offers`                                                                                                                                                                                                                                                                                                                                                             |
| `entity_listing`             | A storefront's `listSeries` / `listContributor` reply: how many books it carries against the page asked for, books for an unknown id, a next page that does not move on, and the profile's byte bounds and `https://` links                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-plugin-abi::validate_entity_listing`                                                                                                                                                                                                                                                                                                                                                             |
| `feed_reply`                 | A storefront's `listFeeds` / `readFeed` reply: how many feeds it names, their ids, text, codes, carriers and `https://` attribution links; how many entries a page carries against the page asked for, their rank order, the list date and a next cursor that does not repeat                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | `bookclerk-plugin-abi::validate_feed_list` / `validate_feed_page`                                                                                                                                                                                                                                                                                                                                           |
| `plain_fetch`                | A storefront's `fetchTitle` reply: the carrier it fetched, the files it streams by role, how many there are, and each file's key and validator                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-plugin-abi::validate_plain_fetch`                                                                                                                                                                                                                                                                                                                                                                |
| `fetch_format`               | A streamed fetched file's `contentType` and first bytes: when the host picks the extension, and so the format acquire reads, of a file a guest sent                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-plugin-abi::fetch_format`                                                                                                                                                                                                                                                                                                                                                                        |
| `fetch_resume`               | A streamed fetched file's start offset, validator, declared size and the bytes it sends: when the host appends guest bytes to a file it kept from an earlier attempt                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-plugin-abi::fetch_resume`                                                                                                                                                                                                                                                                                                                                                                        |
| `metadata_editions_reply`    | A metadata provider's `editions` reply: how many groups it answers against the ISBNs asked, each group's asked identifier answered once, the carriers of its editions against the media kinds asked, and how many identifiers and editions each group carries, and that edition ratings are finite                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-plugin-abi::validate_metadata_editions`                                                                                                                                                                                                                                                                                                                                                          |
| `metadata_person_reply` | A metadata provider's `person` reply: how many biographies and pictures it carries, each biography's language against the languages asked, text and licence, each picture's address, and every credit's size and control characters | `bookclerk-plugin-abi::validate_metadata_person`, `decode_metadata_person_bytes` |
| `metadata_passages_reply`    | A metadata provider's `passages` reply: how many passages it carries, each one's kind, its language against the languages asked, the size and control characters of its text, its `https://` source address, revision, SPDX licence and title                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | `bookclerk-plugin-abi::validate_metadata_passages`                                                                                                                                                                                                                                                                                                                                                          |
| `metadata_file_record`       | A metadata-file dialect's `parse` answer about a sidecar file: the fields it says the file states, their values and size caps, credit roles, dates and chapter order, and the dialect's declared fields                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-plugin-abi::validate_metadata_file_record`                                                                                                                                                                                                                                                                                                                                                       |
| `listening_history_reply` | An integration's `listeningSessions` reply: how many sessions a page holds, each one's ids, book identifiers, times and seconds heard, and the cursor the host keeps | `bookclerk-plugin-abi::read_listening_history` |
| `notifier_reply`             | A notifier's `send` reply (sent, whole or per recipient, retried after a capped wait, or failed, with a cut reason), its `checkDeliverability` report, and the address documents a `validateDestination` answer or a patron's form carries                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-plugin-abi::notifications`                                                                                                                                                                                                                                                                                                                                                                       |
| `observability_reply`        | An observability destination's `logs`, `traces`, `metrics` or `dataPoints` reply (delivered, partly refused within the batch, retried after a capped wait, or failed, with a cut message)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-plugin-abi::observability`                                                                                                                                                                                                                                                                                                                                                                       |
| `observability_hot_rows`     | Another node's local observability store answering `hotRows` during a query fan-out: its rows as one Parquet file per table, or that it paged its window out, and the keys of files the asker must skip or read                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-plugin-abi::observability::checked_hot_rows`                                                                                                                                                                                                                                                                                                                                                     |
| `observability_query_reply`  | A local observability store's `query` answer: its column names, the rows body as a JSON array of arrays of scalars, the row and size caps, the truncated flag and the keys of files it left out, before the web API and CLI show it                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-plugin-abi::observability::checked_query_rows`                                                                                                                                                                                                                                                                                                                                                   |
| `observability_store_file`   | A Parquet file a local observability store reads back from its `FILES` bucket to answer a query: its columns, time column and values                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-plugin-observability-store::files::read_parquet`                                                                                                                                                                                                                                                                                                                                                 |
| `observability_store_key`    | An object key a local observability store's `FILES` bucket lists back: the table, row range, writer and sequence it trusts to admit files to a query, delete them past retention and skip files it holds in memory                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-plugin-observability-store::files::parse_key`                                                                                                                                                                                                                                                                                                                                                    |
| `personal_state_reply` | A storefront's `readPersonalState`, `writePersonalState` or `listWantedTitles` reply: an account holder's listening position, finished flag, star ratings and review per title, the paging cursor and sync token, the outcome of each change the host pushed, and the titles they want to read with their identifiers | `bookclerk-plugin-abi::validate_read_personal_state`, `validate_write_personal_state`, `validate_wanted_titles` |
| `observability_store_query`  | The SQL an operator sends a local observability store through `POST /api/observability/query`: the tables it may name, the read-only refusal and the answer's columns and rows                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-plugin-observability-store::query::referenced_tables`, `run`                                                                                                                                                                                                                                                                                                                                     |
| `observability_attribute`    | The JSON text and key a query hands a local observability store's `attribute(attributes, key)` SQL function: the value it reads out of the object                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-plugin-observability-store::functions::attribute_value`                                                                                                                                                                                                                                                                                                                                          |
| `observability_query_tables` | The SQL an operator sends to `POST /api/observability/query`, read to choose which store tables the other replicas send their unwritten rows of                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-observability::query_tables::store_tables_read`                                                                                                                                                                                                                                                                                                                                                  |
| `observability_settings`     | The library's `observability` settings document an operator sends to `PUT /api/config/domains/core.observability`: its tables, options, rates, levels, destination names and routes                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-observability::parse_settings`                                                                                                                                                                                                                                                                                                                                                                   |
| `content_coding`             | A compressed answer an origin sends a native plugin over the socket proxy: the `Content-Encoding` and the gzip, zlib or brotli body, decoded chunk by chunk as it streams in                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-plugin-sdk::http::content_coding::Decoder`                                                                                                                                                                                                                                                                                                                                                       |
| `otlp_response`              | An OTLP/HTTP receiver's answer to an observability destination: the status, `Retry-After`, content type and the export response or error body, read into the outcome the host acts on. The TypeScript and Python SDKs replay the same seeds as shared vectors against their own readers                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-plugin-sdk::otlp::otlp_outcome`                                                                                                                                                                                                                                                                                                                                                                  |
| `notify_raise`               | A plugin's `NOTIFY.raise`: the `/notify/raise` JSON body and the Cap'n Proto raise, their type id, fields, patron id, link path, group key and alert                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-plugin-abi::notifications::check_raise_params`                                                                                                                                                                                                                                                                                                                                                   |
| `notify_report` | A notifier's `NOTIFY.report`: the `/notify/report` JSON body and the Cap'n Proto reports, their count, event and message ids, recipient keys and codes | `bookclerk-plugin-abi::notifications::check_report_params` |
| `ai_run_reply`               | A model plugin's reply to a run (for text embeddings the vector count, length, finite values, revision and fallback indexes; for speech to text the text, revision, language, confidence and word times; each against the run it answers) and its model listing                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-plugin-abi::ai::check_run_output`, `check_models`                                                                                                                                                                                                                                                                                                                                                |
| `ai_run`                     | A plugin's `AI.run`: the `/ai/run` JSON body and the Cap'n Proto run, their model name and the input for one task (texts to embed, or audio with its language and hints)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-plugin-abi::ai::check_binding_run_params`                                                                                                                                                                                                                                                                                                                                                        |
| `bucket_request`             | A plugin's `[[buckets]]` calls: the `/bucket/*` JSON bodies and `get` / `put` queries, their keys and list prefixes, and the operator folder the host joins them to                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-workerd::granted_bucket`, `bookclerk-plugin-abi::bucket`                                                                                                                                                                                                                                                                                                                                         |
| `metrics_data_point`         | A plugin's `[[metrics.datasets]]` writes: the `/metrics/write` JSON body, its blobs, doubles, index and base64 bytes, and the points a native guest's `writeDataPoints` call carries, against the per-point and per-invocation limits                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `bookclerk-workerd::granted_metrics`, `bookclerk-plugin-abi::metrics_datasets`                                                                                                                                                                                                                                                                                                                              |
| `exponential_histogram`      | The doubles, blobs and sampling weights of a plugin's data points as the host aggregates them into explicit and exponential histograms: bucket budgets, merges and weighted counts                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-observability::exponential`, `bookclerk-observability::datasets`                                                                                                                                                                                                                                                                                                                                 |
| `notify_address_body`        | The `address` object of a patron's `POST /api/me/notifications/destinations` body: a flat object of strings with no key written twice                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `bookclerk-plugin-abi::notifications::AddressFields`                                                                                                                                                                                                                                                                                                                                                        |
| `browse_revision`            | The `since` token on `GET /api/library/works` and the revisions eligible for a conditional response                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk_library::reconcile_browse_revision`                                                                                                                                                                                                                                                                                                                                                              |
| `linked_works_page`          | The `q` search grammar and matching, `after` cursor, sorted linked holdings and `work_ids` attachment selector of `GET /api/config/join/window`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk_control_plane::WindowSearch::parse`, `matches`, `WindowSnapshot::page`, `attachments`                                                                                                                                                                                                                                                                                                            |
| `library_search_query` | The `q` search text of `GET /api/library/works` and of a listening app's search: its grammar and the index query it becomes | `bookclerk-search::SearchText::parse`, `WorkSearchIndex::ranking` |
| `unsubscribe_token`          | The token in the unsigned `/unsubscribe/{token}` routes and the one-click `POST` body: which patron, address and notification type one click turns off                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-library::unsubscribe::open` and `is_one_click_body`                                                                                                                                                                                                                                                                                                                                              |
| `local_wake_request`         | The body of the daemon's local wake route, `POST /api/local/wake`: which topics' workers a local CLI command wakes                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-library-schema::commit_signal::parse_wake_request`                                                                                                                                                                                                                                                                                                                                               |
| `local_access` | Whether a request comes straight from this computer, judged by its peer address, `Host` and proxy headers, and whether it may have a recovery copy of the library key (`POST /api/config/master-key/recovery-copy`) | `bookclerk-secrets::local_access::is_direct_loopback` and `RecoveryCopyRule` |
| `local_identity` | What a local program and the daemon tell each other before the operator token is sent: the challenge in `POST /api/local/identity`, and the answer the CLI reads from whatever listens on the port | `bookclerk-secrets::local_identity::IdentityChallenge::parse` and `is_local_identity` |
| `entity_browse_cursor`       | The `cursor` query parameter of the Library's series, authors and narrators lists, and of its works ordered or filtered by taste: a token the caller sends back                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-library::EntityBrowseCursor::decode` and `TastePageCursor::decode`                                                                                                                                                                                                                                                                                                                                                             |
| `notify_cursor`              | The `cursor` query parameter of the notification delivery log and a patron's inbox: a token the caller sends back                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-library::NotifyCursor::decode`                                                                                                                                                                                                                                                                                                                                                                   |
| `event_consent`              | What an approved plugin receives of an event: the approved scope names against the event and its publisher, and the payload another plugin wrote, without who it is about                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-plugin-manifest::event_access`, `bookclerk-library::payload_without_identity`                                                                                                                                                                                                                                                                                                                    |
| `event_read`                 | A plugin's request to read past events (`EVENTS.read`): the `/events/read` JSON body, its cursor, the Cap'n Proto request and page codecs, and the consent, page and time bounds                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-plugin-abi::validate_event_read_request`                                                                                                                                                                                                                                                                                                                                                         |
| `delete_if_match`            | The object key and provider identity in a `Destination.deleteIfMatch` RPC request                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-plugin-abi::read_delete_if_match`                                                                                                                                                                                                                                                                                                                                                                |
| `sized_body`                 | An object body a storage plugin streams, such as a stored cover, against the size the plugin gave for it and the reader's limit                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-storage::read_sized_body`                                                                                                                                                                                                                                                                                                                                                                        |
| `storage_reply`              | A storage plugin's replies to intent operations: `moveMany`, `deleteMany`, `headMany`, `translateKeys` and `changes` replies, the hinted `list` page and the streamed `put` result, checked against the request that asked for them                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-plugin-abi::validate_move_many_page` and siblings                                                                                                                                                                                                                                                                                                                                                |
| `socket_request`             | A plugin's host-brokered socket request (`Sockets.connect`): its URL (`ws://`, `wss://` or `tls://host:port`), headers, subprotocols or ALPN ids, heartbeat pairs, attachment, trust anchors' DER shape and `tls://` server name, a timed heartbeat and its matchers (`Sockets.setHeartbeat`), and the `SocketMessage` the host delivers to a socket handler                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-plugin-abi::sockets`                                                                                                                                                                                                                                                                                                                                                                             |
| `origin_request`             | What a relay ingress plugin hands the host: the framed `POST /origin/fetch` body on the isolate bridge, request heads (method, target, headers, client address), response heads, and the public origin `Ingress.start` reports                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-plugin-abi::origin`                                                                                                                                                                                                                                                                                                                                                                              |
| `sign_in_answer`             | The browser sign-in the host serves on the library's own origin: request targets and headers it forwards to a storefront, and the storefront's answer, the form it asks for, the form as the browser submits it and the URLs it sends the browser to                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-plugin-abi::sign_in`                                                                                                                                                                                                                                                                                                                                                                             |
| `sign_in_visit`              | Who may open a page of a store sign-in the host serves: a browser request's method, target, cookies and the header fields that tell a page from its parts                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-integrations::sign_in_visit`, `carries_page_cookie`, `opens_kept_answer`                                                                                                                                                                                                                                                                                                                         |
| `socket_broker`              | What the socket broker does with a remote WebSocket server's frames and closes and a plugin's socket requests: automatic replies, timed heartbeats and their acknowledgements, deliveries, attachments, the per-instance limit and close reporting                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-workerd::socket_table`                                                                                                                                                                                                                                                                                                                                                                           |
| `socket_route`               | A workerd plugin's `env.SOCKETS` calls on the granted reverse channel: the `POST /sockets/<op>` JSON body for `connect`, `send`, `close`, `attachment`, `heartbeat` and `list`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-workerd::granted_sockets`                                                                                                                                                                                                                                                                                                                                                                        |
| `activity_route`             | A workerd plugin's `env.ACTIVITY` and `env.PATRONS` calls on the granted reverse channel: the `POST /activity/<op>` and `POST /patrons/<op>` JSON bodies, and the consent scope each one asks for                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-workerd::granted_activity`                                                                                                                                                                                                                                                                                                                                                                       |
| `library_route`              | A workerd plugin's `env.LIBRARY` and `env.DISCOVER` calls on the granted reverse channel: the `POST /library/<op>` and `POST /discover/<op>` JSON bodies including the single-book radar limit and invalid batches                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-workerd::granted_library`                                                                                                                                                                                                                                                                                                                                                                        |
| `webhook_route`              | A workerd plugin's `env.WEBHOOKS` calls on the granted reverse channel: the `POST /webhooks/<op>` JSON body for `url`, `pull` and `ack`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-workerd::granted_webhooks`                                                                                                                                                                                                                                                                                                                                                                       |
| `webhook_message`            | The Cap'n Proto `Webhooks` messages a native plugin sends the host (pull and ack requests) and its answers to requests (`WebhookResponse`), and the deliveries and requests the host hands out                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-plugin-abi::webhooks`                                                                                                                                                                                                                                                                                                                                                                            |
| `webhook_request`            | A request on the public webhook route `POST /hooks/<token>/<name>` from anyone on the Internet: its body, headers, HMAC-SHA256 or Ed25519 signature and timestamp                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-workerd::webhook_request`                                                                                                                                                                                                                                                                                                                                                                        |
| `guest_read_relay`           | A plugin binding read relayed frame by frame: each adapter frame checked against the receipt-wrapped request before the plugin sees it                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-library-schema::GuestReadRelay`                                                                                                                                                                                                                                                                                                                                                                  |
| `guest_sql_authz`            | Guest SQL authorization, every host-issued policy shape                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | `bookclerk-plugin-abi::GuestSqlPolicy`                                                                                                                                                                                                                                                                                                                                                                      |
| `mux_peer`                   | Peer frames on the multiplexed byte link                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `bookclerk-plugin-sdk::mux`                                                                                                                                                                                                                                                                                                                                                                                 |
| `book_title`                 | A store's title and series position, read for which book of the series they name before two works are joined                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-resolve`                                                                                                                                                                                                                                                                                                                                                                                         |
| `library_resolve`            | Store listings resolved into works, expressions and editions                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-resolve`                                                                                                                                                                                                                                                                                                                                                                                         |
| `node_frame`                 | Node-to-node frames on the library socket, including the public origin a branch reports in its heartbeat                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `bookclerk-node-proto::Frame`, `BranchOrigin::parse`                                                                                                                                                                                                                                                                                                                                                        |
| `node_account_bundle`        | Store accounts and their secrets a library sends a joining branch for its person, a branch offers its library (`accounts.add`), and a sign-in a keeping branch pushes there (`accounts.update`) or the library answers its first push with (`reconcile`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `bookclerk-node-proto::parse_account_bundle`                                                                                                                                                                                                                                                                                                                                                                |
| `person_records`             | Records of a person's own state a branch pushes to its library (`person.push`) and the library answers a pull with (`person.records`): versions, references, kinds, languages, reading days, review text, change times and limits, checked against an independent restatement of the rules (`fuzz/oracles/person_records.rs`); an accepted batch re-encodes to the same records                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-node-proto::parse_person_records`, `person_records_problem`                                                                                                                                                                                                                                                                                                                                      |
| `linked_feed`                | Recommendation cards a branch or clerk sends its library with `discover.feed` and the library answers with `discover.cards`: origins, hops, labels, links, editions, prices and limits, checked against an independent restatement of the rules (`fuzz/oracles/linked_feed.rs`); an accepted list re-encodes to the same cards                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-node-proto::parse_linked_feed`, `linked_feed_problem`                                                                                                                                                                                                                                                                                                                                            |
| `shared_branch_bootstrap`    | The bootstrap a library sends a joining shared branch: its `[database]` connection, its PostgreSQL URL and the data-encryption key, which the shared branch writes as its own and keeps in its master key store                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-node-proto::parse_shared_branch_bootstrap`                                                                                                                                                                                                                                                                                                                                                       |
| `destination_filter`         | A storage destination's filter: the body of `PUT /api/config/plugin-instances/{id}/filter` and the stored `core.destination` document                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `bookclerk-config::parse_destination_filter`                                                                                                                                                                                                                                                                                                                                                                |
| `intake_settings`            | A drop folder's settings: the body of `PUT /api/config/plugin-instances/{id}/intake` and the stored `core.intake` document                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-config::parse_intake_settings`                                                                                                                                                                                                                                                                                                                                                                   |
| `intake_items`               | A drop folder's listing: object keys, sizes and change signatures grouped into items and settled                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-intake::ItemGrouper`, `step`                                                                                                                                                                                                                                                                                                                                                                     |
| `cookie_write` | Whether a state-changing request may use a session cookie: its method, path and `Cookie`, `Origin`, `Referer` and `Host` headers | `bookclerk-config::CookieWrite::allowed` |
| `output_copies`              | A library's extra copies of every book, the `copies` array of the `core.output` document (`PUT /api/config/domains/core.output` and the stored row)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-config::OutputCopy`, `validate_copies`                                                                                                                                                                                                                                                                                                                                                           |
| `output_languages`           | The languages a library keeps from a delivery with several audio streams: the `languages` array of the `core.output` document (`PUT /api/config/domains/core.output` and the stored row) and the `output.languages` setting                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-config::OutputLanguage`, `validate_output_languages`, `parse_output_languages`                                                                                                                                                                                                                                                                                                                   |
| `folder_rules` | Which folders an operator may let a plugin read or write (a storage plugin's root, a requested host file): the resolved path against the protected folders, their holes and the files directory | `bookclerk-config::FolderRules` |
| `destination_id`             | A destination id another node sends: an acquire plan's destination and upload records naming the owner's storage plugin instances                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-config::DestinationId::new`                                                                                                                                                                                                                                                                                                                                                                      |
| `cache_settings`             | `cache.*` values from the settings API and CLI: the image caches' budget and unviewed age                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-config::parse_cache_setting`                                                                                                                                                                                                                                                                                                                                                                     |
| `traceparent`                | A web request's W3C `traceparent` header, which continues the caller's trace when the request carries credentials                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-config::trace_context::TraceParent::parse`                                                                                                                                                                                                                                                                                                                                                       |
| `client_address` | The `Forwarded` and `X-Forwarded-For` headers of a web request, which name the client sign-ins are throttled by when the peer is a trusted proxy | `bookclerk-config::client_address_key` |
| `relayed_log_line`           | A jailed helper's or guest's stderr line, which the host relays into its own log at the level the line names (never above WARN)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-config::parse_relayed_line`                                                                                                                                                                                                                                                                                                                                                                      |
| `diagnostics_submit_reply`   | The diagnostics collector's reply to an uploaded report, whose `report_id` and `access_code` join the install's report history                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-config::parse_submit_reply`                                                                                                                                                                                                                                                                                                                                                                      |
| `diagnostics_lookup_reply`   | The diagnostics collector's answers to a report lookup and deletion, which the daemon and CLI show the operator with issue and pull request links                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-config::parse_lookup_reply`, `parse_delete_reply`                                                                                                                                                                                                                                                                                                                                                |
| `accept_language`            | A browser's `Accept-Language`, which preselects the store on the Audible sign-in page the library serves to whoever opens it                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-audible-catalog::marketplace_for_languages`                                                                                                                                                                                                                                                                                                                                                      |
| `audible_price` | The `price` object of an Audible catalog product: list, sale and member prices, their currencies and the credit price | `bookclerk-plugin-source-audible` |
| `audible_catalog`            | Audible public catalog answers (search results, titles looked up by ASIN and a title's similar titles), which the `audible` guest turns into Discover candidates with their genres and author ASINs, and host enrichment reads for ASINs                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `bookclerk-audible-catalog::parse_catalog_products`                                                                                                                                                                                                                                                                                                                                                         |
| `audible_contributor` | Audible's catalog reply for an author, whose biography and photo the author's page shows | `bookclerk-audible-catalog::parse_contributor` |
| `audible_personal`           | Audible's signed replies about the account holder's own state (last positions, finished marks, their wishlist, its state and the cursor that carries its page token back, their own review, the answer to a review save, and the content metadata whose content reference a position write names), which the `audible` guest's `readPersonalState` and `writePersonalState` turn into the patron's position, finished marks, star ratings and review; the oracle also builds reply entries from the parsed answers the way the guest does and runs them through the host's reply check (the guest's own assembly, such as runtime conversion and field selection, is covered by its unit tests)                                                                                                                                                                                                                                                                                               | `bookclerk-audible-catalog::personal` (`parse_last_positions`, `parse_finished_page`, `parse_user_review`, `review_saved`, `parse_content_acr`, `parse_wishlist_page`, `parse_collection_state`, `WishlistPlace::parse`)                                                                                                                                                                                                                                                             |
| `audible_series`             | Audible's catalog reply for a series product, whose child books and series positions the `audible` guest's `listSeries` hands the catalog fill                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-audible-catalog::parse_series_listing`                                                                                                                                                                                                                                                                                                                                                           |
| `download_resume`            | A store CDN's `Content-Range` and status when a guest resumes an interrupted download, which decide whether the body is appended to the bytes already on disk                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | `bookclerk-plugin-sdk::resume` (`parse_content_range`, `next_step`)                                                                                                                                                                                                                                                                                                                                         |
| `html_parse`                 | A store's HTML page as a storefront guest reads it: the tree the reader builds (implied ends, void and raw text elements, references, the depth cap) and the elements a selector picks                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-plugin-sdk::html`                                                                                                                                                                                                                                                                                                                                                                                |
| `offer_terms` | The offer a storefront guest puts on a catalog hit and a purchase hint: prices, the regular price and end of a sale, and credits | `bookclerk-storefront` (`From<abi::CatalogHit>`, `From<abi::PurchaseHint>`) |
| `throttle_reason`            | A store's refusal text, which the `audible` guest reads from a refused license request to tell throttling (which pauses the whole account) from a plain refusal                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-storefront::is_throttle_reason`                                                                                                                                                                                                                                                                                                                                                                  |
| `plan_authz`                 | Scan, acquire and fill requests a Member sends (over HTTP or through their branch), authorized against the store accounts linked to them, and an operator's fill request                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-control-plane::plan_scan` / `plan_acquire` / `plan_fill`                                                                                                                                                                                                                                                                                                                                                       |
| `clerk_authorization`        | A clerk's library card, the `Authorization: Bookclerk-Clerk <token>` header value that signs a request in as a person                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `bookclerk-node-proto::parse_clerk_authorization`                                                                                                                                                                                                                                                                                                                                                           |
| `clerk_authorize`            | A clerk's authorization request, the `/oidc/authorize` query that decides whether the library shows its library card consent page and where it sends the code                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | `bookclerk-node-proto::parse_clerk_query`, `clerk_request_problem`                                                                                                                                                                                                                                                                                                                                          |
| `branch_authorize` | A joining install's authorization request, the `/oidc/authorize` query that decides whether the library shows its branch approval page and where it sends the code | `bookclerk-node-proto::parse_branch_query`, `branch_request_problem` |
| `id_token` | What a sign-in provider sends the library: its discovery document, its keys (JWKS), and the signed ID token | `bookclerk-oidc::verify_id_token_with_jwks`, `Endpoints::from_discovery` |
| `sign_in_profile` | The profile a sign-in provider gives of the person signing in (ID token claims, userinfo, Apple's form post, GitHub and Discord profiles): their id, email, whether it is verified, picture and roles | `bookclerk-oidc::UpstreamProfile`, `github_verified_email`, `collect_role_claims` |
| `clerk_token_request`        | A library card's token exchange, the body of `POST /api/clerk/v1/token` and its match against the code the library stored                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-node-proto::parse_clerk_token_request`, `clerk_exchange_matches`                                                                                                                                                                                                                                                                                                                                 |
| `node_enroll`                | What a library and a joining install send each other before either knows the other: the invite token, the bodies of `POST /api/node/v1/enroll` and `/enroll/oauth`, the library's `info`, and its signed answer                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-node-proto::parse_invite_token`, `parse_invite_enroll`, `parse_branch_enroll`, `OwnerInfo`, `LibraryKey::verify_enroll_answer`                                                                                                                                                                                                                                                                                            |
| `branch_confirm_request`     | What a signed-in caller sends to let a branch in: the bodies of `POST /api/config/node-invites` and `POST /api/config/branches/confirm`, and the second factor those and the one of `POST /api/auth/branch-consent` carry                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-node-proto::parse_node_invite`, `parse_branch_confirm`, `parse_step_up`                                                                                                                                                                                                                                                                                                                                                  |
| `patron_link_request`        | What a patron's browser sends a branch's patron link routes, the bodies of `POST /api/me/linked-libraries/start`, `/callback` (what the library put on the browser's address) and `/unlink`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-node-proto::parse_patron_link_library`, `parse_patron_link_callback`                                                                                                                                                                                                                                                                                                                             |
| `clerk_token_answer`         | A library's answer to a clerk's token exchange, read on the clerk before it seals the library card and records the library                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-node-proto::parse_clerk_token_answer`                                                                                                                                                                                                                                                                                                                                                            |
| `clerk_stores_answer`        | A library's answers to a clerk that connects store accounts: its stores, the person's accounts there, and the one-use path of a browser sign-in, which the clerk opens on the library's origin                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-node-proto::parse_clerk_stores`, `parse_clerk_sign_in_page`                                                                                                                                                                                                                                                                                                                                      |
| `clerk_store_request`        | What a clerk sends its library to connect a store account: the store, and for a store that takes a password the email and password the library signs in with                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-node-proto::parse_clerk_store_sign_in`, `parse_clerk_store_password`                                                                                                                                                                                                                                                                                                                             |
| `copy_range`                 | The `Range` header of a copy download, `GET /api/copies/v1/{copy_id}/files/{n}`, and of the book-sample routes (`/api/library/editions/{id}/sample`, `/api/samples/{token}`), which decides which bytes are sent                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-node-proto::parse_copy_range`                                                                                                                                                                                                                                                                                                                                                                    |
| `upload_part`                | The `Content-Range` header of an upload `PUT`, `/api/node/v1/uploads/{upload_id}/files/{n}`, which decides which bytes of a declared file the body is, or that it only asks where the owner is                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-node-proto::parse_upload_range`                                                                                                                                                                                                                                                                                                                                                                  |
| `tunnel_policy`              | Paths of requests a relay ingress plugin carries from the public internet on the `tunnel` transport, which reach the router unless refused as operator-only or outside the exposure the operator chose                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | `bookclerk-node-proto::normalize_tunnel_path`, `tunnel_refusal`                                                                                                                                                                                                                                                                                                                                             |
| `copy_answer`                | A library's answer to a copy download, read on the branch or clerk that took the copy: where its head ends, how many bytes follow and where in the file they are written                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `bookclerk-node-proto::copy_answer_head_end`, `parse_copy_answer`                                                                                                                                                                                                                                                                                                                                           |
| `clerk_socket_frame`         | The clerk socket's frames, `GET /api/clerk/v1/connect`: what a library reads from a clerk, and what a clerk reads back (changed topics, pages of the library's books with the person's marked, the grant of a copy with its download token, and the person's own records both ways)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-node-proto::parse_clerk_frame`, `parse_library_frame`, `ClerkScope::allows`                                                                                                                                                                                                                                                                                                                      |
| `instance_config`            | A plugin instance's settings, table rows included: the `settings` object of `PUT /api/config/plugin-instances/{id}/config` and the row text of `bookclerk plugins config set`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | `bookclerk-control-plane::PluginInstanceConfigV1::validate`, `parse_setting_text`                                                                                                                                                                                                                                                                                                                           |
| `job_cap_request`            | A branch's job cap for one library, the body of `POST /api/config/join/capacity`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-control-plane::parse_job_cap_request`                                                                                                                                                                                                                                                                                                                                                            |
| `sharing_request`            | A branch's sharing and work settings for one library, the body of `POST /api/config/join/sharing`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | `bookclerk-control-plane::parse_sharing_request`                                                                                                                                                                                                                                                                                                                                                            |
| `branch_request`             | An interlibrary request, the body of `POST /api/branch-requests`, and a request that the library download a book it holds, the body of `POST /api/download-requests`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-control-plane::parse_branch_request`, `parse_download_request`                                                                                                                                                                                                                                                                                                                                   |
| `take_title_request`         | A request to add a free title from an open store to the library, the body of `POST /api/store-books/take`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-control-plane::parse_take_title`                                                                                                                                                                                                                                                                                                                                                                 |
| `members_books_request`      | A library operator's "Acquire all of this branch's members' books" choice, the body of `PUT /api/config/branches/members-books`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-control-plane::parse_members_books_request`                                                                                                                                                                                                                                                                                                                                                      |
| `upload_manifest`            | What a patron sends to start and fill an upload: the body of `POST /api/uploads` and the `Upload-Offset` header of each `PATCH /api/uploads/{id}/files/{member_no}`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-control-plane::parse_upload_manifest`, `parse_upload_offset`                                                                                                                                                                                                                                                                                                                                     |
| `member_controls_request`    | Member controls an Owner or Administrator changes: the bodies of `PATCH /api/users/default-controls` and `PATCH /api/users/{id}/controls`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | `bookclerk-control-plane::parse_default_controls_patch`, `parse_user_controls_patch`                                                                                                                                                                                                                                                                                                                        |
| `patron_sharing_request` | What patrons may see of each other, as a patron or an Administrator sets it: the bodies of `PATCH /api/sharing/me` and `PATCH /api/sharing/library` | `bookclerk-control-plane::parse_patron_sharing_patch` |
| `patron_scope_request`       | A patron scope an Owner or Administrator sets: the bodies of `PUT /api/users/default-scope` and `PUT /api/users/{id}/scope`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-library::config_documents::parse_default_scope_request`, `parse_user_scope_request`                                                                                                                                                                                                                                                                                                              |
| `chapter_request`            | An Administrator's chapter list for an edition or the claim to pin, the bodies of `PUT /api/library/editions/{id}/chapters` and `PUT /api/library/editions/{id}/chapters/pin`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | `bookclerk-library::parse_chapter_edit_request`, `parse_chapter_pin_request`                                                                                                                                                                                                                                                                                                                                |
| `work_split_request`         | An Administrator's choice of expressions to move out of a wrongly merged work, the body of `POST /api/library/works/{id}/split`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | `bookclerk-library::parse_work_split_request`                                                                                                                                                                                                                                                                                                                                                               |
| `playback_request`           | What a player sends the playback routes: the bodies of `POST /api/playback/sessions`, `.../{id}/sync` and `.../close`, `PUT /api/playback/progress/{edition_id}`, `POST /api/library/editions/{id}/bookmarks` `PUT /api/playback/bookmarks/{id}` and `PUT /api/playback/queue`, the `cursor` of `GET /api/playback/progress`, and the path of `GET /api/playback/sessions/{id}/tracks/{n}`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-library::parse_playback_sync_request`, `parse_progress_cursor`, `parse_open_session_request`, `parse_progress_edit_request`, `parse_new_bookmark_request`, `parse_bookmark_edit_request`, `parse_playback_queue_request`, `parse_track_path`                                                                                                                                                                                     |
| `player_request`             | What a player app sends the `/player` API: the bodies of `POST /player/login`, session syncs, offline sessions, progress changes and bookmarks, card tokens (`Authorization: Bearer` or `?token=`), list and detail queries, author, series and file ids and a file's language in paths, and the browser sign-in's queries                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-player-api::request`, `ids`, `oauth`                                                                                                                                                                                                                                                                                                                                                             |
| `access_token` | The access token an app sends in the `Authorization` header of `GET /oidc/userinfo` | `bookclerk-player-api::access_token::AccessTokenKey::verify` |
| `player_socket`              | Text frames a player app sends on the live socket, `GET /player/socket.io/` (Engine.IO 4 and Socket.IO 5 over a websocket)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-player-api::socket::parse_client_frame`                                                                                                                                                                                                                                                                                                                                                          |
| `stats_request` | What a signed-in caller sends the stats routes: the bodies of `PATCH /api/stats/settings` and `PUT /api/stats/goal`, and the `period` and `tz` of the pages | `bookclerk-library::parse_stats_settings_request`, `parse_shared_goal_request`, `parse_stats_query` |
| `taste_request`              | What a patron sends the taste routes: the bodies of `POST /api/discover/taste/radar`, `POST /api/discover/taste/matches`, `PATCH /api/discover/taste/axes/{axis_id}` and `PATCH /api/discover/taste`, and the axis and work ids in their paths                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-library::parse_taste_radar_request`, `parse_taste_matches_request`, `parse_taste_axis_request`, `parse_taste_settings_request`, `TasteAxisId::parse`, `TasteWorkId::parse`                                                                                                                                                                                                                                                      |
| `works_filters_request` | The `filters` a signed-in caller sends `GET /api/library/works`: a JSON object from facet to values; and the `sort` and `min_match` of `GET /api/discover/search`, as far as they name the caller's taste | `bookclerk-library::parse_works_filters`, `ByTaste::parse` |
| `preferences_request`        | What a signed-in caller sends `PATCH /api/preferences`: the views, sorts, language, theme, shelf and store lists, My Taste chart and Library layout                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-library::parse_preferences_patch` (the route reads the same type with the JSON extractor)                                                                                                                                                                                                                                                                                                        |
| `follow_request`             | What a patron sends the follow routes: the bodies of `PUT /api/follows/{kind}/{id}` and `POST /api/series/{id}/wish`, and the id in their paths (also of `DELETE /api/follows/{kind}/{id}`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-library::parse_follow_request`, `parse_series_wish_request`, `FollowEntityId::parse` (the routes read the same request types with the JSON extractor)                                                                                                                                                                                                                                            |
| `biography_request` | An Administrator's biography of an author or narrator, the body of `PUT /api/contributors/{id}/biography` | `bookclerk-library::parse_biography_request` |
| `fingerprint_segment` | One stored segment of an audio fingerprint, as the database plugin hands it back | `bookclerk-fingerprint::segment::decode` |
| `transcript_file` | A transcript file stored beside an audio file, as a storage destination hands it back | `bookclerk-transcript::file::Transcript::parse` |
| `public_url` | The address of a cover, an audio sample or a store page, as a store or a metadata source gave it, before a plugin is given it | `bookclerk-library::is_public_url` |
| `transcript_words` | One stored segment of the words of a transcript, as the database plugin hands it back | `bookclerk-transcript::words::SpokenWords::read_segment` |
| `personal_request`           | What a patron sends about their store sync, ratings, reading and reviews: the `review` object, the rating fields (`rating_overall`, `rating_performance`, `rating_story`) and the reading fields (`is_finished`, `reading_status`, `started_on`, `finished_on`) of `PUT /api/library/works/{id}/state`, and the body of `POST /api/portal/sources/{source}/connections/{account_id}/personal-sync`, `/scan` or `/permissions/{permission}`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-library::parse_review_request`, `parse_work_state_review` (the route reads the same `ReviewEdit` and runs its `validate`), `parse_work_state_ratings` (the route reads the same fields into a `RatingsRequest` and runs its `validate`), `parse_work_state_reading` (the route reads the same fields into a `ReadingRequest`, runs its `validate`, then `settle`), `parse_personal_sync_request`, `parse_account_scan_request`, `parse_account_permission_request` |
| `work_tags_request`          | An Administrator's library tags for a work, the body of `PUT /api/library/works/{id}/tags`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-library::parse_work_tags_request`                                                                                                                                                                                                                                                                                                                                                                |
| `collections_request`        | An Administrator's collections for the library, the body of `PUT /api/library/collections` and the stored `core.collections` document                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `bookclerk-library::config_documents::parse_collections_request`                                                                                                                                                                                                                                                                                                                                            |
| `connections_request`        | A branch Owner's store connections to add to one library, or one to disconnect: the bodies of `POST /api/config/join/connections` and `POST /api/config/join/connections/disconnect`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-control-plane::parse_add_connections_request`, `parse_disconnect_request`                                                                                                                                                                                                                                                                                                                        |
| `account_mail_request`       | Account mail's notifier, the body of `PUT /api/notifications/account-mail`, and the token of a verification link, the body of `POST /api/auth/verify-email`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `bookclerk-library::notifications::parse_account_mail_settings`, `parse_verify_email_request` (the routes read the same request types with the JSON extractor)                                                                                                                                                                                                                                              |
| `connected_services_request` | What a patron's browser sends the connected services routes: a link address's one-time token from `POST /api/me/connected-services/pending` and `/confirm`, the link to end from `/remove`, and the plugin to make a link code for from `/code` and `POST /api/plugins/link-codes`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-library::parse_patron_link_body`, `parse_patron_link_removal`, `parse_link_code_request` (the routes read the same request types with the JSON extractor)                                                                                                                                                                                                                                                                   |
| `password_reset_request`     | Self-service password reset and recovery: the address from `POST /api/auth/password-reset`, a link's token from `/check` and `/passkey`, the finish body from `/finish`, the recovery body from `/recovery`, a cancel link's token from `POST /api/auth/recovery/cancel`, and the Owner's waits from `PUT /api/auth/recovery-policy`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | `bookclerk-library::notifications::parse_password_reset_ask`, `parse_password_reset_link`, `parse_password_reset_finish`, `parse_password_reset_recovery`, `parse_recovery_cancel`, `parse_recovery_policy` (the routes read the same request types with the JSON extractor)                                                                                                                                |
| `oidc_refresh_token` | The refresh token an app presents to `POST /oidc/token` and `POST /oidc/revoke` | `bookclerk-library::OidcRefreshToken::parse` |
| `provider_sign_in` | The ID token claims that show whether an Owner just signed in at an identity provider, from the callback of `GET /api/auth/oidc/elevate` | `bookclerk-library::signed_in_since` |
| `passkey_claim`              | The account and passkey a sign-in with no username claims: the user handle and credential id of an assertion from `POST /api/auth/passkeys/login/finish`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `bookclerk-library::claimed_passkey`                                                                                                                                                                                                                                                                                                                                                                        |
| `queue_entry_request`        | The request-queue entry a wish joins, the `queue_entry` field of `POST /api/wishlist`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | `bookclerk-library::QueueEntryRef`                                                                                                                                                                                                                                                                                                                                                                          |
| `pace_request`               | A person's pace for one of their store accounts, the body of `POST /api/portal/sources/{source}/connections/{account_id}/pace`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-library::pacing::parse_pace_request`                                                                                                                                                                                                                                                                                                                                                             |
| `shelf_request`              | What a patron sends a Discover shelf's See all route: the shelf id path part and the `offset`, `limit` and `sort` query parameters of `GET /api/discover/shelves/{shelf_id}`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-discover::parse_shelf_page_request`                                                                                                                                                                                                                                                                                                                                                              |
| `embed_text`                 | The text a book is embedded from: a store's title, genre line and description, cut into pieces at sentence ends and parted by control characters                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | `bookclerk-discover::embed_text`, `KindPlan::of`                                                                                                                                                                                                                                                                                                                                                            |
| `genre_ladders`              | A book's genre line as the taste radar reads it: the genres a radar request sends and those of the caller's works, split into ladders and rungs and matched by path                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-discover::narrowest_genres`, `genre_paths`                                                                                                                                                                                                                                                                                                                                                       |
| `title_meta_fill`            | A signed-in user's title-meta query (the body of `POST /api/discover/title-meta`, each entry of its batch route, and the bodies of `POST /api/discover/title-ratings` and `POST /api/discover/title-sample`) and the storefront catalog-detail lookups its store editions and ISBN plan                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | `bookclerk-discover::check_title_meta_query`, `plan_title_meta_fill`                                                                                                                                                                                                                                                                                                                                        |
| `title_meta_cover`           | Where a title-meta answer's cover is kept: the store products a signed-in user's query names (the body of `POST /api/discover/title-meta` and each entry of its batch route) and the cover URL, ASIN and ISBN that metadata providers return                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | `bookclerk-discover::title_meta_products`, `plan_found_cover`                                                                                                                                                                                                                                                                                                                                               |
| `tray_menu`                  | Menu requests to the Linux tray, which any program on the desktop user's session bus can send: entry ids, layout depths, property names and events                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | `bookclerk-tray`                                                                                                                                                                                                                                                                                                                                                                                            |
| `media_controls`             | Seek and position requests to the desktop window's media controls on Linux, which any program on the desktop user's session bus can send: offsets, positions and track ids                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | `bookclerk-window-policy`                                                                                                                                                                                                                                                                                                                                                                                   |
| `window_policy`              | Requests a page sends on the desktop window's custom scheme, which reach the router with the window's own credential (the operator token or its patron's session cookies) unless refused, the URLs the window is asked to open there or in the system browser, and which pages may start the window's live updates                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `bookclerk-window-policy`                                                                                                                                                                                                                                                                                                                                                                                   |
| `theme_package` | A theme plugin's `theme.json` and PNG logos, and the frozen theme the library stores and reads back | `bookclerk-theme` |

Some boundaries need more than a cell:

- **`granted_http`** covers the request head, body framing, chunked bodies
  and the query string.
- **`egress_policy`** fuzzes the JSON wire form. The workerd `egress.js`
  gate is a separate implementation: `egress_bridge` checks its host
  decisions against `EgressPolicy`, and its User-Agent rule is fuzzed in
  JavaScript ([egress bridge User-Agent rule](#egress-bridge-user-agent-rule)).
- **`abi_decode`** goes through `read_any_message`, and
  **`abi_roundtrip`** through `roundtrip_any_message`.
- **`guest_sql_authz`** lowers each policy as the SQLite and the PostgreSQL
  adapter lower it.
- **`mux_peer`** covers `Open`, `Data`, `Close` and `Window` frames, their
  lengths and their ids.

### Oracles

Most targets check more than "no panic". `sql_parse` checks only that.
The others check:

- **`audible_decrypt`**: with a fixed key, a file with a protected
  (`enca`) track never opens under two key ids and never passes as Adrm; a
  pass that succeeds keeps every input audio track with samples, in order,
  with the same sample sizes and none still marked protected; and a CENC
  pass over an all-clear file copies the payloads unchanged. A file is
  treated as fragmented, and these progressive checks skipped, only by its
  top-level boxes, never by bytes inside `mdat`.
- **`audible_price`**: there is a price exactly when the object states a
  plausible amount. Every price is within half a minor unit of its amount,
  converted with a second table of currency decimals, and reads `FREE`
  exactly at zero. A regular price is the list price of a public
  `lowest_price` below it in the same currency, and a public price is never
  kept as a member's. Credits are the whole number stated, 1 to 100. The
  shared oracle is `fuzz/oracles/audible_price.rs`, replayed from
  `bookclerk-plugin-source-audible`.
- **`audible_library_item`**: an item is a book exactly when it has an
  ASIN and a title, its credits are the item's named authors and then its
  narrators in order, and each carries the Audible id of its own entry when
  that is a valid ASIN, never another's. The shared oracle is
  `fuzz/oracles/audible_library_item.rs`, replayed from
  `bookclerk-plugin-source-audible`.
- **`audible_sign_in`**: an input that starts with `f` is a submitted form,
  any other a page of Amazon's. A form's email (trimmed) and password (as
  typed) are the last ones a second URL decoder reads, taken only on the
  embedded page and never when the form asks for Amazon's own page. On a
  page, the password goes only into the field named `password` and only
  when it is asked for, and the answer is the sign-in code of the address,
  a message that is not blank, or the page unchanged. The input as text in
  Amazon's visible message box is the message, in its script's templates it
  is none, and beside a one-time code field the page goes to the browser.
  The shared oracle is `fuzz/oracles/audible_sign_in.rs`, replayed from
  `bookclerk-plugin-source-audible`.
- **`widevine_device`**: an accepted file is within the size cap, has the
  layout of a version 1 or 2 device file, read a second time by plain
  slicing, and holds a key that is one DER sequence filling its field. Cut
  anywhere inside the layout it is refused, bytes after the client id
  never change the answer, and a refusal's text never quotes the file. As
  the plugin's `widevine_device` setting, text is accepted exactly when a
  second base64 decoder reads an accepted file from it, white space aside,
  and a refusal never quotes the text. The
  shared oracle is `fuzz/oracles/widevine_device.rs`, replayed from
  `bookclerk-plugin-source-audible`.
- **`mp4_parse`**: an untrimmed remux that succeeds keeps every input
  audio track that has samples, in order, with the same sample sizes and
  payload bytes, and writes each track's samples in one run of `mdat`
  after the track before it. The in-place remux of the same file agrees
  with it. Payloads are compared one sample at a time,
  so the check's memory follows the largest sample. A chapter track the
  remux keeps is an input chapter track with the same titles and times,
  named by the audio track that named it, and never the main stream's;
  every other kept audio track with a list of its own still has it. Each
  audio track's single-stream view (`bookclerk_mp4::stream_view`, found through the
  file's top-level boxes as the host finds them) that builds and lies
  inside the input parses as that one track, with its payloads.
- **`sql_lower`**: quoted strings and comments survive lowering verbatim,
  except for documented rewrites.
- **`granted_http`**: chunked decoding is split-invariant and agrees with
  an `httparse` reference decoder. The route body reader (framing dispatch,
  byte cap, end of stream) is split-invariant and yields what the declared
  framing promises.
- **`egress_relay_head`**: byte 0 picks a request head (even) or a
  response head (odd). Every head the relay accepts is one `httparse` reads
  the same way (method, target, status), and a bracketed authority names
  an IPv6 address and nothing else. A rewritten request is in origin
  form with exactly one `host` naming the tunnel target, one `connection:
close` or `upgrade`, none of the stripped proxy and hop-by-hop headers,
  and every other header intact. A final response head carries exactly one
  `connection: close`. The shared oracle is
  `fuzz/oracles/egress_relay_head.rs`, replayed from `bookclerk-workerd`.
  A `CONNECT` to a host with the STARTTLS suffix becomes a framed tunnel to
  the real host, and no plain tunnel keeps the suffix.
- **`egress_starttls_frames`**: the input is fed to the frame decoder in
  reads of varying size and must decode to the same frames and the same
  error as a whole-buffer reference reading of the layout; every decoded
  frame re-encodes to the bytes it came from. The oracle is
  `fuzz/oracles/egress_starttls_frames.rs`, replayed from
  `bookclerk-workerd`. The SDKs' side of the same frames is checked in
  their own languages: `packages/plugin-sdk/scripts/test-tcp.mjs` and
  `packages/plugin-sdk-python/tests/test_tcp.py` feed random streams to
  the decoders against a whole-buffer reading, and random relay answers to
  an upgrade against an oracle of the TLS-boundary rules.
- **`bridge_error`**: an error the parser takes from a bridge body agrees
  with an independent `serde_json::Value` reading (an `error` object with a
  string `code` and `message` and an object, `null` or absent `details`),
  and every envelope that reading accepts is accepted once re-encoded
  canonically. A failure lookup's reply names no error for a success
  status or a `401`, and for a failure status names exactly what that
  reading finds. The shared oracle is `fuzz/oracles/bridge_error.rs`,
  replayed from `bookclerk-workerd`.
- **`workerd_control`**: a port the parser accepts agrees with an
  independent `serde_json::Value` reading, every listen object that reading
  accepts is accepted once re-encoded canonically, and no structured log
  line (the input wrapped as a `console.*` message) yields a port. The
  shared oracle is `fuzz/oracles/workerd_control.rs`, replayed from
  `bookclerk-workerd`.
- **`egress_policy`**: deny allows nothing. Loopback, private and metadata
  addresses need a CIDR in every spelling (trailing dot, fullwidth digits,
  legacy `127.1`, hex and octal IPv4). `*.suffix` never matches `xsuffix`,
  `*` never matches an IP literal and never grants a socket,
  percent-encoded hosts never match, and the JSON round-trips. The
  guest's own `User-Agent` is kept only on hosts an own-agent pattern
  matches, never through a `*` entry however it is spelled, and every
  other request gets the host's agent. The isolate tunnel rule
  (`allows_isolate_tunnel`) is exactly the union of the fetch, redirect and
  TCP rules, on any port. A fetch entry grants only its own port, or 80
  and 443 when it names none. A local name lets only that exact name, or
  the identical literal, reach a local-network address, and never
  loopback or link-local. A pending setting destination grants nothing:
  every rule answers the same without it, and it labels only its own host
  and port.
- **`setting_destination`**: an accepted value derives one destination
  with a port and a host free of wildcards, percent signs and whitespace
  (a name within DNS limits), never from a value with credentials. Deriving its display form gives it
  back, its grant entries are already normalized (the `domains` entry
  names exactly its port), and its scope agrees with an independent
  reading of the host. The shared oracle is
  `fuzz/oracles/setting_destination.rs`, replayed from
  `bookclerk-plugin-manifest`.
- **`media_address`**: leading `d:`, `t:` and `m:` lines are the naming
  plugin's fetch, TCP and media hosts; the rest is the address. An accepted
  address, read by hand rather than with a URL parser, is `https` with
  nothing but a host name in its authority (no credentials, port, IP
  literal or loopback name), an approved pattern covers that host label by
  label, and checking it again gives it back unchanged. The shared oracle
  is `fuzz/oracles/media_address.rs`, replayed from
  `bookclerk-plugin-manifest`.
- **`egress_bridge`**: for a policy the host can emit (every pattern
  already normalized, every CIDR in its `network/prefix` form), each probe
  host (the grants' names and near misses, local names, `localhost` and
  the metadata name, and IP literals in every range and spelling), on
  granted, default and ungranted ports, goes to `allowsFetch` and
  `allowsRedirectTo` as the URL parser prints it and to `allowsTcp` as
  `canonicalSocketHost` returns it, in QuickJS. QuickJS has
  no URL parser, so the target models both with the `url` crate, and the
  Node replay checks those models against Node's parser and the bridge's
  own `canonicalSocketHost`.
  The bridge never allows what `EgressPolicy` refuses, and on a hostname
  the two agree exactly. The shared oracle is
  `fuzz/oracles/egress_bridge.rs`. Its replay in `bookclerk-workerd`
  pins the Rust verdicts in
  `packages/plugin-sdk/scripts/egress_bridge_vectors.json`
  (`UPDATE_FUZZ_SEEDS=1` rewrites it), and `npm run test:egress-bridge`
  (in the `plugin_sdk_abi` check) replays them against the bridge under
  Node, which also checks the oracle's model of the URL parser. Where a
  newer Node accepts a host the model refuses (Node 26 passes invalid
  `xn--` labels through), the replay holds the gate to the Rust verdicts
  on the raw host instead.
- **`plugin_manifest`**: `format_manifest` round-trips, and a deny manifest
  yields a deny policy. No binding takes the reserved `NETWORK` name, only
  a string setting with `network` carries `default_port`, and a destination
  derived from a network setting's default has a host and a nonzero port.
  Only an observability store takes `data_points`, and a store never takes
  `tail`, and a `[source_ids]` label is 1 to 64 lower-case letters, digits,
  `-` or `_` and not reserved. A `[link_codes]` table names a queue the
  plugin consumes, comes with `patrons:write`, takes at least one kind of
  code, and its words are bounded single lines
  (`fuzz/oracles/link_codes.rs`). The consent scopes parse back from their names and cover every
  event the manifest subscribes to and sends, once per publisher it names,
  with a reason for each required one. That oracle is
  `fuzz/oracles/plugin_scopes.rs`, replayed from
  `bookclerk-plugin-manifest`.
- **`cron_schedule`**: an accepted schedule round-trips through its
  normalized source, and `next_after` / `latest_at_or_before` agree with a
  minute-by-minute scan of `matches`. The shared oracle is
  `fuzz/oracles/cron_schedule.rs`, replayed from
  `bookclerk-plugin-manifest`.
- **`host_file_target`**: accepted exactly when an independent
  restatement of the rules accepts, with the same root and parts; an
  accepted target is rooted at `/` or a drive and has no empty, `.` or
  `..` part, a protected target stays protected one level deeper, and a
  target the manifest parser also reads is judged the same by both. The
  shared oracle is `fuzz/oracles/host_file_target.rs`, replayed from
  `bookclerk-plugin-manifest`.
- **`genre_labels`**: the input is a record's labels, one per line, pieces
  split by `>`, source ids after `#`. Bounding keeps the ABI caps and is
  idempotent, the stored text reads back to exactly the bounded paths
  (names only, separators neutralized), and each matched path gives one
  outcome per piece, known concepts only, never a concept beside its own
  ancestor. The shared oracle is `fuzz/oracles/genre_labels.rs`, replayed
  from `bookclerk-genres`.
- **`abi_decode`**: the traversal budget is derived from the input size.
  Structured seeds cover the book records, the metadata replies and the
  cover request and reply (`structured_*.bin`), the
  `refreshCredentials` params, result and replies
  (`refresh_credentials_*.bin`), plus the typed `limit_exceeded` envelopes (`limit_error_reply.bin`, `caps_reply_*.bin`,
  `empty_reply_*.bin`, `plugin_error_*.bin`). A guest error's `details`
  are kept only as one JSON object that serializes back to itself.
  Selectors 0 to 5 are the hand-written decoders and the generated table
  follows, so adding a hand-written decoder moves every generated seed's
  selector byte (`structured_book_record_seeds_are_current` and
  `refresh_credentials_seeds_are_current` rewrite their seeds with
  `UPDATE_FUZZ_SEEDS=1`). A selector of 255 or more takes a second byte
  (`fuzz/oracles/abi_decode_selector.rs`).
- **`execute_many_admission`**: the shape and type-template rules admit
  exactly the statements an independent restatement admits (equal widths,
  no `parameters` beside the sets, not a `SELECT`, one type per position
  or an unspecified NULL), an admitted template holds the agreed type, the
  set cap refuses exactly the statements over it, and the guest SQL gate
  never admits a statement the rules refuse or a set whose width is not the
  placeholder count. The oracle is `fuzz/oracles/execute_many_admission.rs`,
  replayed from `bookclerk-plugin-abi`.
- **`db_stream`**: decoding a frame stream in one push and in chunks of
  any size agree (both the same reply, or both refused), an accepted
  reply has no statement over the row cap, and it re-encodes to frames
  that decode to the same reply. A streaming decoder (the one the Rust
  SDK's `iterate()` reads with, which keeps no rows) fed the same chunks
  accepts exactly what one push accepts, hands out every row of it once
  and in order, and finishes with the same reply minus its rows. A relay
  (`ExecuteStreamRelay`, behind `ExecuteStream::validated`, which the
  launcher forwards an adapter's stream through) fed the same chunks
  forwards only whole frames, a prefix of its input, and what it
  forwards, ended with its `err` frame when it failed, decodes to what one
  push decodes, or fails where it fails. A frame meter (`ExecuteFrameMeter`,
  which charges a wide frame before the rest of it is read) fed the same
  chunks reports the lengths of the frames the decoder takes. The host's binding path reads
  the stream with `DbStream::frames` and checks each frame with
  `GuestReadRelay`, which is the `guest_read_relay` target. The shared oracle is
  `fuzz/oracles/db_stream.rs`, replayed from `bookclerk-plugin-abi`. The
  TypeScript and Python SDK decoders replay the same seeds and, on every
  run, a fixed set of mutants derived from them with a seeded generator
  (a flipped byte, a truncation, an inserted byte, a duplicated slice),
  holding the first two invariants and typing every refusal.
- **`download_sink_key`**: a key names a slot exactly when it is the
  canonical decimal spelling of an index below the URL count, read digit
  by digit without `str::parse`, so no two keys name one slot. The shared
  oracle is `fuzz/oracles/download_sink_key.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`cover_process`**: an input without a JPEG, PNG or WebP signature is
  refused. An accepted cover yields JPEGs whose markers and frame
  headers, read byte by byte rather than by the `image` crate, show 4:4:4
  sampling, the reported size for the full image, at most 2400 px, and a
  smaller image of the same shape for exactly the sizes below it. One size
  asked for alone, from the full image, is the only one made and has the same
  dimensions. The shared
  oracle is `fuzz/oracles/cover_process.rs`, replayed from
  `bookclerk-cover`, whose replay test also regenerates the image seeds.
- **`cover_token`**: a token opens only when an independent HMAC-SHA256
  re-signing of its URL reproduces it byte for byte, and the URL is `https`
  with a host; a signed URL round-trips, never opens under another key, and
  a one-byte change is refused. The same input as a Gravatar hash names a
  URL only when it is exactly 64 lowercase hex digits, checked byte by
  byte, and that URL is the hash's picture on `www.gravatar.com` with
  nothing else in it. The shared oracle is `fuzz/oracles/cover_token.rs`,
  replayed from `bookclerk-cover`.
- **`destination_filter`**: the input is the request body. It is accepted
  exactly when an independent reading, built on `serde_json::Value` and a
  separate scan for repeated keys, accepts it: an object with at most a
  `rules` array, each rule an object of exactly `field`, `value` and
  `effect`, no key repeated at any level, at most 64 rules, each value
  trimmed, non-empty, at most 128 bytes and free of NUL, a `patron` value a
  positive user id, a `media_kind` value `book` or `podcast`, a `format`
  value a copy format, a `quality` value a copy quality, and no rule given
  twice. An accepted filter holds the oracle's rules in order, survives a
  JSON round trip, and takes or refuses sample books and sample copies
  exactly as the oracle's reading does. The shared oracle is
  `fuzz/oracles/destination_filter.rs`, replayed from `bookclerk-config`.
- **`intake_settings`**: the input is the request body. It is accepted
  exactly when an independent reading, built on `serde_json::Value` and a
  separate scan for repeated keys, accepts it: at most 16 KiB, one object
  of the documented keys with none repeated, whole numbers in range, the
  documented names for `after_ingest` and `attribute_to`, a positive
  `patron` exactly when `attribute_to` is `owner`, `prune_imported_days`
  only with `after_ingest = move`, and at most 64 distinct ignore patterns
  of 1 to 128 bytes with no path separator or control character, with the
  settings written out with every default at most 12 KiB. Accepted
  settings equal the oracle's reading and survive a JSON round trip. The
  shared oracle is `fuzz/oracles/intake_settings.rs`, replayed from
  `bookclerk-config`.
- **`intake_items`**: the first byte picks the attribution mode and a quiet
  period, and the rest is lines of `key<TAB>size<TAB>signature`. Every
  object is ignored, a stray or a member of the same item as an independent
  reading of the key rules says (ignore patterns through a reference
  matcher of its own), the items hold the oracle's members with the member
  cap flagged exactly when a member past it was listed, the signature does
  not depend on listing order and moves with any size change or a member
  past the cap, and `step` makes an item ready only once the quiet period has
  passed, never past the member cap, and never forgets a queued item. The
  shared oracle is `fuzz/oracles/intake_items.rs`, replayed from
  `bookclerk-intake`.
- **`cookie_write`**: one byte picks the method and one says which headers
  are there and which address is configured; then the path, `Cookie`, `Host`,
  `Origin` and `Referer` follow, a line each. A write with a session cookie
  to a route that takes one passes only when the host a browser would read
  from its `Origin` (or `Referer`) is the library's, and an ordinary origin
  of that host always passes. The library's host is the configured one, and
  also the `Host` asked for when that is a loopback address or none is
  configured. With neither header it passes only when none is configured. The
  oracle is `fuzz/oracles/cookie_write.rs`,
  replayed from `bookclerk-config`.
- **`output_copies`**: the first byte picks the main output's copy and the
  rest is the `copies` array, read as the server reads it (`OutputCopy`'s
  serde derive, then `validate_copies`). It is accepted exactly when an
  independent reading, built on `serde_json::Value` and a separate scan for
  repeated keys, accepts it: at most 8 objects of exactly `format` and
  `quality`, a known format, a quality that is `original`, a bitrate the
  MP3 encoder writes or `v0` to `v9` (optionally `-mono`, any ASCII case,
  trimmed, at most 16 bytes), `original` exactly for M4B and as-delivered
  copies, and no copy repeated or equal to the main output's. An accepted
  list holds the oracle's copies in canonical form and survives a JSON
  round trip. The shared oracle is `fuzz/oracles/output_copies.rs`,
  replayed from `bookclerk-config`.
- **`output_languages`**: the first byte picks the form (even: the
  `languages` array of `core.output`, read with `OutputLanguage`'s serde
  derive and `validate_output_languages`; odd: the `output.languages`
  setting, read with `parse_output_languages`) and the rest is the value.
  A tag, trimmed, is accepted exactly when it is 1 to 35 bytes of ASCII
  letters, digits, `-` and `_`, and reads lowercased; the array is
  accepted exactly when every element is such a string, none repeats and
  there are at most 16; the setting skips blank entries, drops repeats
  and keeps at most 16. The oracle reads the array with
  `serde_json::Value` and checks tags byte by byte; an accepted list
  survives a JSON round trip and a round trip through its text form. The
  shared oracle is `fuzz/oracles/output_languages.rs`, replayed from
  `bookclerk-config`.
- **`folder_rules`**: one rule or question per line, a letter and a path:
  `s` a system folder, `h` a hole in one, `a` an always-protected folder,
  `f` the files directory, anything else a path to judge. Reading is refused
  exactly in an always-protected folder, or in a system folder outside every
  hole. Handing a folder over is refused exactly for that too, except that a
  files directory holding no system folder counts as a hole, and for a
  folder that holds a protected one. The oracle compares lists of path
  parts, and checks the folder each refusal names. The shared oracle is
  `fuzz/oracles/folder_rules.rs`, replayed from `bookclerk-config`.
- **`destination_id`**: the input is the id as received, read as UTF-8
  lossily. It is accepted exactly when it is 1 to 64 bytes, each a
  lowercase ASCII letter, a digit, `_` or `-`, checked byte by byte, so no
  separator, dot or control byte reaches a storage key or a table row. An
  accepted id keeps its text and survives a JSON round trip, and JSON
  refuses whatever the parser refuses. The shared oracle is
  `fuzz/oracles/destination_id.rs`, replayed from `bookclerk-config`.
- **`cache_settings`**: the first byte picks the key. A value is accepted
  exactly when, after ASCII whitespace is trimmed, it is one or more ASCII
  digits whose number, read digit by digit with overflow detection, lies in
  the key's documented range, and the parser returns that number. The
  shared oracle is `fuzz/oracles/cache_settings.rs`, replayed from
  `bookclerk-config`.
- **`traceparent`**: the parser accepts exactly the values whose
  dash-separated fields are a version other than `ff`, a trace id and a
  parent id that are not all zeros, and flags, all lowercase hex of the
  W3C lengths; version `00` ends after its flags and a later version ends
  there or continues after a dash. An accepted value formats back to the
  same fields. The shared oracle is `fuzz/oracles/traceparent.rs`, replayed
  from `bookclerk-config`.
- **`client_address`**: the first line is the peer, the second the trusted
  proxies and the rest are headers. A second reading of the rule decides
  the answer: a peer that is not trusted is the client itself; a trusted
  one's client is the rightmost address in the header that is not itself
  trusted, `X-Forwarded-For` before `Forwarded`. Nothing written to the
  left of that address changes the answer. The shared oracle is
  `fuzz/oracles/client_address.rs`, replayed from `bookclerk-config`.
- **`relayed_log_line`**: the parsed text is always a trimmed suffix of
  the line, and the level is never above WARN. A level other than INFO
  comes only from a line whose first word (or second word, after a
  timestamp-shaped first word) is exactly `TRACE`, `DEBUG`, `INFO`, `WARN`
  or `ERROR`, read independently token by token; `ERROR` becomes WARN, and
  the prefix is removed. Any other line comes back whole, trimmed, at INFO.
  The shared oracle is `fuzz/oracles/relayed_log_line.rs`, replayed from
  `bookclerk-config`.
- **`diagnostics_submit_reply`**: a reply longer than 4096 bytes is
  refused. Otherwise it is accepted exactly when, read independently as a
  JSON value, it is an object whose `report_id` is a string that is a
  lowercase hyphenated version-4 UUID, checked group by group, and the
  parser returns that string unchanged. The access code comes back exactly
  when `access_code` is a string of 16 characters, each a digit or an
  uppercase letter other than I, L, O and U, and is otherwise dropped
  without refusing the reply. The shared oracle is
  `fuzz/oracles/diagnostics_submit_reply.rs`, replayed from
  `bookclerk-config`.
- **`diagnostics_lookup_reply`**: each input goes through both the lookup
  and the delete reader for one fixed report ID. An answer longer than
  2 MiB is refused. Otherwise, read independently as a JSON value, it is
  accepted exactly when it is an object for that report with every field
  of its type (only `deleted_at_unix_ms`, `report`, `fix` and the fix's
  fields may be absent or null), issue and pull request links start
  `https://`, levels are the five upper-case names and states `open` or
  `closed`. The accepted answer, serialized, equals the expected one
  rebuilt from the value; another report's ID is `OtherReport`. The
  shared oracle is `fuzz/oracles/diagnostics_lookup_reply.rs`, replayed
  from `bookclerk-config`.
- **`cover_wire`**: the first byte picks the request or the reply decoder.
  An accepted frame re-encodes to exactly its own bytes, and an accepted
  reply carries only JPEG-signed images and a nonzero size. The shared
  oracle is `fuzz/oracles/cover_wire.rs`, replayed from `bookclerk-cover`.
- **`theme_package`**: the first byte picks the reader: a package's
  `theme.json`, a logo, a logo whose chunk checksums are corrected first,
  or a frozen document. An accepted `theme.json` freezes to a document
  that reads back to the same theme under its own revision and no other,
  and an accepted frozen document is byte for byte what the theme writes.
  The style sheet holds only the variables the oracle lists, with values
  from a closed grammar, and its text has WCAG AA contrast by the oracle's
  own formula. An accepted logo is within the size limits by its raw header
  bytes, with nothing after the image. The shared oracle is
  `fuzz/oracles/theme_package.rs`, replayed from `bookclerk-theme`.
- **`tags_read`**: the input is a whole media file. The reader is driven
  twice, supplying each round's spans in order and then reversed, and both
  drives must give the same answer as reading with every byte available up
  front, so the result never depends on how bytes arrive. Every span asked
  for is non-empty and inside the file, within the round and span limits.
  An accepted record passes the host's `TagRecord::validate` and survives
  the worker's `Done` frame unchanged. The shared oracle is
  `fuzz/oracles/tags_read.rs`, replayed from `bookclerk-tags`.
- **`tags_matroska`**: the input is a Matroska or WebM file; one that
  doesn't start with the EBML magic number gets it in front, so every
  input reaches the Matroska reader. It holds every `tags_read`
  invariant, and an accepted file is a Matroska or WebM record with at
  most 32 streams (none for a video without audio) whose ids are distinct
  track numbers that fit 32 bits, names
  Matroska as its chapters' source exactly when it has chapters, and
  never gives a stream chapters of its own while saying it plays the
  file's. Seeds are two-language files with chapters per language, tags
  and a cover before or after the audio, WebM, files cut short, and sizes
  that run past the file or are unknown. The shared oracle is
  `fuzz/oracles/tags_matroska.rs`, replayed from `bookclerk-tags`.
- **`archive_extract`**: the input is an archive, walked twice into memory
  under small caps, once as an upload and once as a plugin package. The walk is deterministic, its report validates under
  the caps it ran with, every written path stays inside the folder by a
  rule written apart from the crate's (relative, no empty, `.` or `..`
  component, no `\`, `:` or control character), no two paths fold to one
  name, and the sink holds exactly the files the report lists with the
  sizes it states. Only a package walk creates folders of its own, by the
  same rule, never where a file is and never in a second spelling. The shared oracle is
  `fuzz/oracles/archive_extract.rs`,
  replayed from `bookclerk-archive`.
- **`native_backup`**: the input is a backup, tried as it is and as the tar
  inside a whole gzip stream. Two reads agree, every file handed over has a
  name on a list written apart from the crate's (never `master.key`,
  `node-identity.json` or a plugin's program), no two names differ only by
  case, and sizes match the headers and stay under the caps. The shared
  oracle is `fuzz/oracles/native_backup.rs`, replayed from
  `bookclerk-archive`.
- **`libation_db`**: the input is a SQLite file, read from disk under small
  caps. The read keeps to its deadline and leaves the file as it was. A file
  it accepts has an ordinary table by each name the query reads, asked of
  SQLite's `table_list` rather than of the schema text the reader checks.
  The shared oracle is `fuzz/oracles/libation_db.rs`, replayed from
  `bookclerk-migrate`.
- **`archive_report`**: the input is a worker's JSON report. A report the
  host accepts names only paths that stay inside the folder by the same
  independent rule, in canonical form and none folding to another, with
  sizes that sum to its total within every cap, and it re-serialises to a
  report that reads back the same. The shared oracle is
  `fuzz/oracles/archive_report.rs`, replayed from `bookclerk-archive`.
- **`tags_wire`**: the first byte picks the request or the reply decoder.
  An accepted request, `Need` or `Failed` frame re-encodes to exactly its
  own bytes; a `Need` names one to 64 non-empty, non-overflowing spans; a
  `Done` record re-encodes to a frame that decodes to the same record. The
  shared oracle is `fuzz/oracles/tags_wire.rs`, replayed from
  `bookclerk-tags`.
- **`model_pack`**: the first byte picks the reader: `0` reads the rest as
  a model description, `255` as a token table after two bytes with the
  token count its description lists, and any other value as a row pack
  whose rows have that many bytes. A description is read as the kind it names, an
  embedding model or a speech model, and the reader that does not know
  the kind agrees with the reader that does. A speech description's
  verdict equals a restatement of its rules written apart from the
  crate's, for a transducer and for a Whisper model. An accepted description names only files that stay
  inside the model directory by a rule written apart from the crate's,
  each once and none named `model.json`, keeps its limits, and writes back
  to JSON that reads as the same description. A row pack's verdict equals
  a layout check written apart from the crate's; an accepted pack places
  every listed token's row in the block and at the offset the layout
  states, gives nothing for a token it does not list, and re-encodes to
  exactly its own bytes. A block is accepted only when it has the digest in
  the head. The reader never asks for more bytes before the rows than the
  file has. A token table's verdict equals a layout check written apart
  from the crate's; an accepted table gives each token exactly the bytes
  the layout states, nothing past the last, and re-encodes to exactly its
  own bytes.
  The shared oracle is `fuzz/oracles/model_pack.rs`, replayed from
  `bookclerk-model-pack`.
- **`sentencepiece_model`**: the first byte picks what the rest is. After
  `0` it is a tokenizer file: whatever it holds, loading it and encoding a
  few texts end without a panic, every id is inside the vocabulary, and a
  limit keeps the first ids. After `1` or `2` it is a text for one of two
  small tokenizers: the ids equal those of a byte-pair encoder written
  apart from the crate's, which uses nothing of the file but the pieces.
  The shared oracle is `fuzz/oracles/sentencepiece_model.rs`, replayed from
  `bookclerk-sentencepiece`.
- **`artifact_url`**: the first byte picks the reader: `0` reads the rest as
  a package URL, any other value as a recorded package coordinate. The rules
  are read from the text by code written apart from the crate's URL parser.
  An accepted URL was written as `https:` or `http:` without a user name or
  password, and the address requested is `https://`, or `http://` to
  `127.0.0.1`, `[::1]` or `localhost` exactly; a plainly written `https://`
  URL is accepted and goes to the host it names; and the stricter check a
  library's URLs get accepts nothing this one refuses. Only a local archive
  or an index that is itself a file may name files on the host. The shared
  oracle is `fuzz/oracles/artifact_url.rs`, replayed from
  `bookclerk-plugin-catalog`.
- **`package_registry`**: the first byte picks the registry, the next line
  the version asked for, and the rest is its answer. A manifest is accepted
  only when it is a version's own, was not yanked and names
  whole SHA-256 digests; a version that is not in the answer has none. The
  manifest address a PyPI project names is followed only when it is one
  `check_remote_url` allows, so no publisher can point the host at an
  address inside the network. Listed packages carry a plugin's name, and
  a version offered as an update is one the answer lists and is newer. The shared oracle
  is `fuzz/oracles/package_registry.rs`, replayed from
  `bookclerk-plugin-catalog`.
- **`storage_naming`**: the first byte picks the templates and the
  replacement rules, the second the longest file name, and each line after
  them is one field, the chapter titles last. Every name is a host key (no
  empty, `.` or `..` segment), has no more folders than its template spells
  and fits the limits. Two editions of one title, one copy per language and
  the chapters of a split book never share a name, whatever the case. The
  shared oracle is `fuzz/oracles/storage_naming.rs`, replayed from
  `bookclerk-acquire`.
- **`model_fetch`**: the first byte picks the reader: `0` reads the rest as
  a registry's token reply, any other value as a model list. An accepted
  token is 1 to 8,192 characters of the bearer-token alphabet, by a rule
  written apart from the crate's, and is the `token` string of the reply
  read as plain JSON. An accepted list offers 1 to 32 models with its
  default among them; every model id is one plain directory name; and the
  token and blob URLs the host would request are `https://` on the listed
  registry host, with no credentials, no stray query, no fragment and no
  path that climbs. The shared oracle is `fuzz/oracles/model_fetch.rs`,
  replayed from `bookclerk-plugin-catalog`. It found that both readers
  took a JSON array of the fields in order; they now take objects only.
- **`media_decode`**: the input is a whole audio file. It is decoded at
  the source's channel count twice and once mixed to mono. An accepted
  stream has a sample rate from 1 Hz to 768 kHz and one or two channels,
  and every chunk is whole frames; the same bytes always give the same
  PCM; and the mono decode accepts exactly the files the source decode
  does, with the same rate and length. A plain 16-bit PCM WAV must decode
  to exactly the samples an independent parser in the oracle reads from
  it. Seeds cover every container and codec the worker reads, including
  HE-AAC, HE-AAC v2, Ogg Opus (mono and stereo), Ogg Vorbis, Matroska
  and WebM (two Opus tracks, FLAC, Vorbis), WMA 1 and 2, raw AC-3 and
  E-AC-3, E-AC-3 in MP4, AC-3 in Matroska, raw AMR-NB and AMR-WB, and
  AMR-WB in 3GP, alone and after a video track. A file that decodes is then decoded again from its middle,
  as a player resumes, which also searches the packets of a WMA file; the
  layout stays the same. The shared oracle is
  `fuzz/oracles/media_decode.rs`, replayed from `bookclerk-codecs`.
- **`chapter_write`**: the input is a whole M4B. Whether its main stream
  has a chapter list is checked against a second walk of its boxes. Then two
  chapter lists are written into it, one after the other. The independent ISO-BMFF parser in
  `bookclerk-mp4` reads each result: a file it could read before is still
  readable, every audio track keeps its sample table and the bytes of its
  samples, the main stream plays the list just written, and another
  stream's own list keeps its titles. Seeds are files with one and with two
  audio tracks, shared and separate lists, references to a missing track
  and to an audio track, two `mdat` boxes, and boxes cut short. The shared
  oracle is `fuzz/oracles/chapter_write.rs`, replayed from
  `bookclerk-codecs`.
- **`tag_fixup`**: the first byte picks what to write (every tag or the
  title alone, a cover, chapters, whether to replace the file's own, whether
  to keep its album) and the rest is the book. Two
  titles are written one after the other. In a book that is accepted the
  audio is untouched, read by code that
  shares nothing with the tag writer: the samples of every MP4 track, an
  MP3's bytes after its ID3 tag and padding, a FLAC's frames and an Ogg file's audio
  pages. The title reads back as the one written. The shared oracle is `fuzz/oracles/tag_fixup.rs`,
  replayed from `bookclerk-codecs`, whose test generates the seeds.
- **`media_keep_codec`**: the input is one audio part, packaged twice
  over into one M4B keeping its audio. A refused part leaves no file
  behind. An accepted M4B has two chapters, the first at 0 ms; the
  independent ISO-BMFF parser in `bookclerk-mp4` reads it, finds an Opus,
  FLAC, ALAC, E-AC-3 or AC-4 sample entry, and every sample lies inside the
  file; the second half of the sample table repeats the first; and the
  same bytes always give the same file. Seeds are Ogg Opus, FLAC and ALAC
  parts, plus AAC and damaged files the packager refuses. The shared
  oracle is `fuzz/oracles/media_keep_codec.rs`, replayed from
  `bookclerk-codecs`.
- **`media_job_reply`**: the first byte, modulo 5, picks the job that was
  asked for (a file, a package of two parts, an alignment of two chapters, a
  stream view, an archive under small caps); the rest is the worker's whole
  reply. An accepted result is the kind that job answers with and stays
  within what it allows, checked on the values rather than by the parser's
  own code: no more chapters than parts, in order, with short titles; an
  alignment's titles exactly those sent; an expansion's counts, sizes and
  relative paths. It encodes to a reply that reads as the same result. A
  refusal's words are bounded and hold no control characters. The shared
  oracle is `fuzz/oracles/media_job_reply.rs`, replayed from
  `bookclerk-media`.
- **`media_pcm_wire`**: the first byte, modulo 3, picks a request body, a
  reply body, or the worker's whole output. An accepted request or reply
  re-encodes to exactly its own bytes, and a reply's fields are within the
  wire's limits, checked against the constants rather than the decoder's
  own code. The whole output is fed to `ReplyReader` in pieces whose sizes
  come from the input: the replies it yields re-encode, concatenated, to
  exactly the bytes it consumed, it yields nothing after an error, and
  every `Pcm` that `ReplyOrder` admits holds whole frames of the `Format`
  it admitted first. When the first byte divided by 3 is odd, the output
  is read as a sample's instead: `ReplyOrder` admits only a `Format` of at most 48 kHz, then
  `Encoded` frames, and refuses `Pcm`; a PCM stream refuses `Encoded`. The
  shared oracle is `fuzz/oracles/media_pcm_wire.rs`,
  replayed from `bookclerk-media`.
- **`cache_headers`**: the first byte, modulo 4, picks a mode. A built
  `If-None-Match` list of well-formed tags matches exactly when one of
  them is the current tag, strong or weak. Any raw header that matches,
  other than `*`, contains the quoted tag, and padding it with whitespace
  never changes the answer. A built `Cache-Control` list (with `Age`) gets
  the storage decision and freshness lifetime the oracle works out on its
  own. Any raw set of upstream headers gives a lifetime between the floor
  and ceiling, is refused storage only when `no-store` appears, and keeps
  an `ETag` only as the trimmed header. The shared oracle is `fuzz/oracles/cache_headers.rs`,
  replayed from `bookclerk-cover`.
- **`abi_roundtrip`**: a value the decoder accepts re-encodes, re-decodes
  and compares equal (`read(write(v)) == v`).
- **`scan_page`**: the input splits into the cursor the host sent, the
  account it asked for and a `ScanPage` message. The host accepts the page
  exactly when an independent check of every rule agrees: at most
  `MAX_SCAN_PAGE_BOOKS` books and as many removed ids, a cursor and token
  within `MAX_SCAN_CURSOR_BYTES`, a next cursor that is empty or differs
  from the one sent, books for that account only, no blank product or
  removed id, every book naming its three kinds with a work kind and
  carrier inside a fixed audio declaration, and refreshed credentials that are absent, empty, or one
  JSON object within `MAX_REFRESHED_CREDENTIAL_BYTES` (the same
  `validate_refreshed_credentials` check the host runs on a
  `PlainFetch` reply's refreshed credentials). An accepted
  page round-trips through the codec and is accepted again. The shared
  oracle is `fuzz/oracles/scan_page.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`account_permission`**: the first line is the error's code and the rest
  its `details` as JSON. The host reads a permission exactly when an
  independent check of each character agrees: code `forbidden`, reason
  `account_permission_needed`, a manifest key, and a service name that is
  plain text, never a URL or markup. What it reads is what the guest sent,
  and once allowed it allows that pair and no other. The shared oracle is
  `fuzz/oracles/account_permission.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`quality_offers`**: byte 0 is how many title ids the host sent and the
  rest is a `QualityOffersResult` message. The host accepts the reply
  exactly when an independent check agrees: no more answers than titles
  sent, every found offer within `MAX_OFFER_CHANNELS`,
  `MAX_OFFER_SAMPLE_RATE_HZ` and `MAX_OFFER_BITRATE_KBPS` with an AAC
  profile only on AAC, and refreshed credentials that are absent, empty,
  or one JSON object within `MAX_REFRESHED_CREDENTIAL_BYTES`. An accepted
  reply round-trips through the codec and is accepted again. The shared
  oracle is `fuzz/oracles/quality_offers.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`entity_listing`**: byte 0 is the page the host asked for, byte 1 the
  page size, and the rest is an `EntityListing` message. The host accepts
  the reply exactly when an independent check agrees: no more books than
  the page size asked for or `MAX_ENTITY_PAGE`, no books when the id is
  not found, a next page (when named) past the one asked for, and a
  profile whose name, description and links are within
  `MAX_ENTITY_NAME_BYTES`, `MAX_ENTITY_DESCRIPTION_BYTES` and
  `MAX_ENTITY_URL_BYTES`, with only `https://` links. An accepted reply
  round-trips through the codec and is accepted again. The shared oracle
  is `fuzz/oracles/entity_listing.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`feed_reply`**: byte 0 picks the reply, even for a `FeedList` and odd
  for a `FeedPage`. For a page, byte 1 is the page size the host asked
  for, byte 2 the length of the cursor it sent, then the cursor bytes, and
  the rest is the message. The host accepts a list exactly when an
  independent check agrees: at most `MAX_FEEDS` feeds with unique ids of
  lowercase letters, digits, `-`, `_` and `.`, a title, subtitle and
  attribution label within their byte bounds, short region and language
  codes, an `https://` attribution link, and each carrier named once. It
  accepts a page when no more entries than the page size asked for or
  `MAX_FEED_PAGE`, ranks start at 1 and never go down, the list date is
  `YYYY-MM-DD`, and the next cursor is within `MAX_FEED_CURSOR_BYTES` and
  not the cursor asked for. An accepted reply round-trips through the
  codec and is accepted again. The shared oracle is
  `fuzz/oracles/feed_reply.rs`, replayed from `bookclerk-plugin-abi`.
- **`metadata_editions_reply`**: byte 0 picks how many of four fixed
  ISBNs the host asked about (`byte % 5`), byte 1 whether it asked for
  audio editions only (odd) or any carrier (even), and the rest is the
  `MetadataEditions` message. The host accepts it exactly when an
  independent check agrees: no more groups than ISBNs asked, each group
  names an asked ISBN that no other group repeats, at most
  `MAX_METADATA_GROUP_IDENTIFIERS` work and other identifiers and
  `MAX_METADATA_GROUP_EDITIONS` editions, each edition with a carrier the
  request allows, at least one identifier and no NaN or infinite
  rating, and every identifier a trimmed value of 1 to 193 bytes with no
  control character. An accepted reply round-trips through the codec and
  is accepted again. The shared oracle is
  `fuzz/oracles/metadata_editions_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`metadata_person_reply`**: byte 0 picks how many of three fixed
  languages the host asked for (none means any), and the rest is the
  `MetadataPerson` message. A reply is accepted exactly when it carries
  at most eight biographies and eight pictures; each biography has a
  language tag of 2 to 35 letters, digits and `-` whose primary subtag
  was asked, a text of 1 to 32 KiB with no control characters but tab
  and line breaks, and, when given, an SPDX-style licence; each picture
  has an `https://` address; and every source name, page address,
  revision, credit and licence keeps its size and has no control
  characters. An accepted reply re-encodes and decodes back equal. The
  oracle is `fuzz/oracles/metadata_person_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`audible_contributor`**: the biography says what the reply's `bio`
  says, character for character once white space and markup are set
  aside, as plain text whose only control character is a line break; the
  photo is the trimmed `profile_image_url` when that is an `https://`
  address, else absent. The oracle is
  `fuzz/oracles/audible_contributor.rs`, replayed from
  `bookclerk-audible-catalog`.
- **`metadata_passages_reply`**: byte 0 picks how many of three fixed
  languages the host asked for (`byte % 4`; none means any language),
  and the rest is the `MetadataPassages` message. The host accepts it
  exactly when an independent check agrees: at most `MAX_PASSAGES`
  passages, none of kind `unspecified`, each language a tag of 2 to 35
  letters, digits and `-` starting with a letter whose primary subtag
  was asked (when any was), text that is not blank, at most
  `MAX_PASSAGE_BYTES` and free of control characters but tab and line
  breaks, an `https://` source address with a host and no white space,
  a non-blank revision, an SPDX-style licence and a title, each field
  within `MAX_PASSAGE_FIELD_BYTES`. An accepted reply round-trips
  through the codec and is accepted again. The shared oracle is
  `fuzz/oracles/metadata_passages_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`plain_fetch`**: the input is a `PlainFetch` message. The host accepts
  it exactly when an independent check agrees, against a fixed declaration
  that fetches audio: the carrier is audio, there are at most 512 files,
  every file has a role, a key of 1 to 64 bytes of `[a-z0-9-]` that no other
  file repeats, and a validator of at most 256 bytes; there is at most one
  `whole` file, `cover`, `catalogRecord`, `annotations` and `companionPdf`
  file, and the
  reply lists `part`s or `archive`s or a `whole` file but not both. The
  check of a records-only reply (`validate_store_records`) agrees with a
  second recount: at most one `catalogRecord` and one `annotations` file and
  nothing else, so no reply passes both checks. An accepted reply
  round-trips through the codec, its timeline cuts included, and is
  accepted again. The storefront keeps a cut only up to ten minutes at
  each end (`TimelineCut::bounded`, unit-tested in `bookclerk-storefront`). The shared oracle is
  `fuzz/oracles/plain_fetch.rs`, replayed from `bookclerk-plugin-abi`. The
  file bodies are bytes the host copies without parsing; where a body may
  start and how long it may run is `fetch_resume`, and the format its first
  bytes name is `fetch_format`.
- **`fetch_format`**: the input is a file's role, the guest's `contentType`
  (or none) and the file's first bytes. The extension the host names the
  file with is exactly what an independent table gives the content type's
  essence (the text before any `;`, trimmed, compared ignoring ASCII case),
  or, for an unknown type, what an independent list of magic numbers gives
  the first 64 bytes (an EBML header is WebM when those bytes spell
  `webm`, else Matroska); bytes past them never change it. MP4 audio is `m4b`
  exactly for the whole edition, a companion PDF is always `pdf`, and every answer is one of the host's
  fixed extensions, so acquire never reads a guest-chosen one. A file counts as a PDF exactly
  when `%PDF-` ends within its first 1,024 bytes. The shared
  oracle is `fuzz/oracles/fetch_format.rs`, replayed from
  `bookclerk-plugin-abi`; the host drain calls the same functions.
- **`fetch_resume`**: the input describes one streamed body (its start
  offset, validator and declared size), what the host offered and held for
  the file, and the lengths of the chunks the body sends. A body may
  continue a held file exactly when an independent truth table allows it:
  it starts at 0, or it starts no further than its declared size, the host
  offered that very offset, holds a record of
  the file, and the validator (or, when the earlier file had none, a
  declared size) is unchanged; a refusal names the first condition that
  failed. A chunk is accepted exactly when the body's bytes, counted in
  128-bit arithmetic from its start offset, stay within the declared size; a
  refused chunk moves nothing, and a body is short exactly when it ends
  before its size. So no guest byte lands past the size the guest declared.
  The shared oracle is `fuzz/oracles/fetch_resume.rs`, replayed from
  `bookclerk-plugin-abi`; the host drain calls the same functions.
- **`metadata_file_record`**: the input is a `MetadataFileRecord` message.
  The host accepts it exactly when an independent restatement of every
  rule agrees: no field or credit role listed twice, a value only for a
  field in `present`, each credit's role in `creditRoles`, labels on one
  non-blank line within their caps, a partial ISO date, list and chapter
  caps, and chapters in start order with no depth jump. An accepted
  record is then checked against a fixed `abs_metadata_json` dialect,
  and passes exactly when it states only that dialect's fields and roles.
  An accepted record round-trips through the codec and is accepted again.
  The shared oracle is `fuzz/oracles/metadata_file_record.rs`, replayed
  from `bookclerk-plugin-abi`.
- **`listening_history_reply`**: the input is one `listeningSessions`
  reply as an unpacked message. Decoding never panics. The reader refuses
  exactly a page over the ABI's limits on sessions and cursor length, or
  with a NUL in the cursor. Of a page it accepts, it keeps the sessions the
  oracle's own reading keeps, in the reply's order: ids of 1 to 200 bytes
  without a NUL, times in order and within the calendar, and some time
  heard. A finite length over the time that passed between them, however
  large, counts as that time.
  The shared oracle is `fuzz/oracles/listening_history_reply.rs`, replayed
  from `bookclerk-plugin-abi`.
- **`notifier_reply`**: byte 0 modulo 3 picks a `NotifySendReply` message
  (0), an address document as text (1) or a `NotifyDeliverabilityReply`
  message (2). A reply counts as sent exactly when
  it is the `ok` arm (a whole message answered `deferred` is retried and one
  answered `rejected` failed), keeping a provider or message id only when it
  is a non-empty line within the field cap; of the first 50 recipients those
  with a well-formed new key stay, with a code only when it is short and of
  the code alphabet, and a reply left with none of the recipients it named is
  ambiguous. An `err` reply is retried exactly for `rate_limited`,
  `unavailable`, `deadline_exceeded` and `cancelled`, waiting only on
  `rate_limited` and never past an hour; and every reason is the error
  text with control, line-separator and bidi characters blanked, cut to
  512 bytes on a character boundary. The reply round-trips through the
  codec. An address document is accepted exactly when it is one JSON
  object of at most 16 distinct identifier keys with one-line string values
  within the field cap, re-serialises to text that parses back equal, and
  fits a fixed `email` (required) and `name` field list exactly when it has
  a non-blank `email` and no other key. A deliverability report is refused
  exactly when it has more than 8 checks or 32 pieces of advice; otherwise
  every list keeps its order and count, every text is cut to the longest
  prefix within its cap with control and layout characters blanked, a
  report link survives exactly when it is a credential-free `https` URL
  within the field cap, `skipped` advice is shown as `warning`, and at most
  8 sources are kept. The shared oracle is
  `fuzz/oracles/notifier_reply.rs`, replayed from `bookclerk-plugin-abi`.
- **`observability_reply`**: four bytes of record count (little endian),
  then an `ObservabilityReply` message. A reply is delivered exactly when
  it is the `ok` arm; a partial success refuses at most the batch's record
  count and is never retried; it is retried exactly for the `retry` arm and
  the `unavailable`, `rate_limited`, `deadline_exceeded` and `cancelled`
  errors, waiting only when the platform gave a non-zero wait and never
  past five minutes; every other error fails the batch. Every message is
  the text with control characters blanked, cut to the longest prefix
  within 1,024 bytes. The reply round-trips through the codec. The shared
  oracle is `fuzz/oracles/observability_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`observability_hot_rows`**: four bytes of the `maxBytes` the asker
  sent (little endian), then the JSON of an `ObservabilityHotReply` as the
  node queue carries it. A `pagedOut` answer is kept as such; a
  `pagedOutFiles` answer keeps its keys exactly when they meet the limits
  on skip keys below; a `rows`
  answer is accepted exactly when an independent reading agrees: every
  table is `logs`, `spans` or `metrics` at most once, each body starts and
  ends with `PAR1`, there are at most 16 skip keys of 1 to 1,024 visible
  ASCII bytes each (no space, quote or backslash), and the bodies and keys
  together stay within `maxBytes` and 40 KiB. An
  error answer is refused with its message cut to 1,024 bytes. The shared
  oracle is `fuzz/oracles/observability_hot_rows.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`observability_query_reply`**: four bytes of the `maxRows` the host
  asked for (little endian), then an `ObservabilityQueryReply` message.
  The rows are accepted exactly when an independent reading agrees: 1 to
  256 column names, each 1 to 256 bytes with no control character, and a
  rows body of at most 480 KiB that is a JSON array of arrays, every kept
  row (at most `maxRows`, never more than 10,000) holding one scalar per
  column, and at most 512 omitted keys of 1 to 1,024 visible ASCII bytes
  each. A kept answer has at most that many rows, is truncated exactly
  when the store said so or rows were dropped, and keeps no control
  character in a text cell other than tab and newline. The reply
  round-trips through the codec. The shared oracle is
  `fuzz/oracles/observability_query_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`personal_state_reply`**: byte 0 picks the reply (exactly 2 a
  `listWantedTitles`, any other even value a `readPersonalState`, odd a
  `writePersonalState`). A `listWantedTitles` page is framed by the cursor
  it answers (one byte of length, then the cursor) and is accepted exactly
  when it has at most 50 titles with distinct references of 1 to 256 bytes,
  one-line titles within 2,048 bytes, at most 16 one-line authors within
  256 bytes, at most 16 valid identifiers in each of the two lists, an
  `https` cover URL that names a host (no IP address) and no user within
  2,048 bytes, and a cursor and credentials as for a read. For the other two, byte 1 is how many
  product ids the host asked for or sent (`p0`, `p1`, …), and a read then
  carries one byte of cursor length and the cursor it sent; the rest is the
  reply message. A reply is accepted exactly when an independent reading
  agrees: at most 50 entries or outcomes, each product id 1 to 256 bytes
  with no control character and never repeated, a read naming only asked
  ids (any id on a delta read, which asks for none) and a write only ids it
  sent, timelines within 1,000 hours, ratings within five stars, a review
  title within 256 bytes with no control character and a review text within
  8 KiB with only line breaks and tabs as control characters, outcome texts
  within 1,024 bytes, a write's stop code and message within the same bound
  and no stop message or wait without a code, cursor and sync token within the scan cursor cap, a
  next cursor that is empty or not the one sent, and refreshed credentials within
  their cap. An accepted reply round-trips through the codec. The shared
  oracle is `fuzz/oracles/personal_state_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`observability_store_file`**: one byte that picks the table (`logs`,
  `spans` or `metrics`), then a file as the store's bucket hands it back.
  The reader must refuse it or return batches that carry exactly the
  table's columns, whose time column the range filter reads, and that write
  back to a file that reads to the same number of rows and writes the same
  bytes again. A file whose footer places a column chunk at a negative
  offset or past its end is refused before any page is read (the
  `parquet` reader would panic on it; regression input
  `regression_negative_column_offset.bin`). So is one whose page headers
  do not fit together, such as page encodings or level sizes the store
  never writes (regression input `regression_page_encoding.bin`). When the
  Parquet crate's own
  page reader can walk its pages, they must decompress to no more than the
  page check counted (a file that reader cannot walk skips this
  comparison). A page
  check held one byte short of the file's largest row group must refuse
  it, no accepted row group may declare more than the fixed 32 MiB, the
  rows read may not outnumber the rows its pages declare or the most one
  file may hold, and a
  read with half the budget its rows take must be refused or stay within
  it. The shared oracle is
  `fuzz/oracles/observability_store_file.rs`, replayed from
  `bookclerk-plugin-observability-store`.
- **`observability_store_key`**: the bytes of a key (UTF-8, lossily
  decoded, at most 1 KiB). An accepted key starts with a kept table's
  folder, ends in `.parquet` and names five fields, or six when the last
  is a merge level (`c` compacted or `h` hourly rollup) with the merge's
  id of 16 hexadecimal digits (followed by `p` for a merge not yet
  checked), that an independent split reads to
  the same times, writer, sequence, length and level, with the first time
  not after the last; only an object of exactly the named length counts
  as whole, and a pending merge never does and covers nothing; its range overlaps itself and
  nothing past it, a key the store would write for the same fields parses
  back to them, and a merged file covers exactly its writer's raw files of
  the same table and hour with a lower or equal sequence (coverage between
  merged files, which also compares their level, is checked by the
  crate's unit tests). The shared oracle is `fuzz/oracles/observability_store_key.rs`,
  replayed from `bookclerk-plugin-observability-store`.
- **`observability_store_query`**: the bytes of a query (UTF-8, lossily
  decoded, at most the ABI's SQL limit). The store admits it only when it
  is one statement naming `logs`, `spans`, `metrics`, `data_points` or
  lower-case dataset names (views of `data_points`) alone, then runs it
  over empty tables of the real schemas. A statement that `sqlparser`
  reads as anything but a query, `EXPLAIN` of a read or `DESCRIBE` must be
  refused, and an answer must carry 1 to the column cap of names without
  control characters and a JSON array of at most four rows, each as wide
  as the columns, within the reply cap. The shared oracle is
  `fuzz/oracles/observability_store_query.rs`, replayed from
  `bookclerk-plugin-observability-store`.
- **`observability_attribute`**: the bytes up to the first NUL are the
  object text and the rest the key (both lossily decoded). The value
  `attribute()` reads must match an independent `serde_json::Value`
  reading (a string as itself, a number, boolean, array or object as its
  JSON text, nothing for a missing key, a `null` or text that is not an
  object), and the same call through SQL, as a constant and over a
  `VALUES` column, must answer the same. An object serialised from the
  input's lines as key and value pairs, plus a number, an array and a
  `null`, must answer each value it holds and nothing for a key it does
  not. The shared oracle is `fuzz/oracles/observability_attribute.rs`,
  replayed from `bookclerk-plugin-observability-store`.
- **`observability_query_tables`**: the bytes of a query (UTF-8, lossily
  decoded, at most the ABI's SQL limit). Every table the store's own
  reading (`referenced_tables`, which also maps dataset names to
  `data_points`) finds in it must be among the tables the host asks other
  replicas for, so an accepted query never runs without their rows. The
  shared oracle is `fuzz/oracles/observability_query_tables.rs`, replayed
  from `bookclerk-observability`.
- **`observability_settings`**: the bytes of a settings document. It is
  accepted exactly when an independent reading of the JSON value agrees:
  the document, every signal block, the destinations table and each of its
  entries are objects, no object writes a key twice, no unknown key
  appears, rates lie in 0 to 1, levels and redaction modes are known
  words, the metrics interval lies in 10 to 3600 seconds, each signal
  (tail consumers, `{"service": name}` objects, included) routes to at
  most 16 names and the destinations table holds at most 64 entries. An accepted document reads the same values the oracle reads,
  round-trips through serialisation, and passes the routing check against
  a fixed set of installed destinations exactly when every route names one
  instance that carries the signal. The shared oracle is
  `fuzz/oracles/observability_settings.rs`, replayed from
  `bookclerk-observability`.
- **`content_coding`**: a byte choosing the coding (`gzip`, `deflate`,
  `br` or `X-Gzip`), a byte of chunk size, then the encoded body. The
  decoder must give the same answer, bytes or failure, whether the body
  arrives whole or in chunks of that size, and must decode exactly what
  `flate2`'s or `brotli-decompressor`'s whole-buffer reader decodes when
  that reader used the whole gzip or zlib body (for `br`, whenever both
  decode). Bodies that expand past 8 MiB are not compared. The shared
  oracle is `fuzz/oracles/content_coding.rs`, replayed from
  `bookclerk-plugin-sdk`.
- **`otlp_response`**: two bytes of status (little endian, modulo 600),
  a byte choosing the content type, a byte of `Retry-After` length (`0xFF`
  for none) and that header, then the body. The outcome equals a
  restatement that reads the body with its own protobuf field walker and
  rejected-count rule: a 2xx is `ok`, or `partial` when its
  `partial_success` (protobuf, or JSON for `application/json`) rejects
  records, the count read from a varint, a string of ASCII digits or a
  whole non-negative JSON number and capped at 2^53 - 1; 408, 429, 502,
  503 and 504 retry, waiting the `Retry-After` seconds or HTTP date up to
  five minutes; anything else fails. Every message starts with
  `HTTP <status>`, carries the body's message when one is readable and
  is cut on a character boundary within 1,024 bytes. The shared oracle
  is `fuzz/oracles/otlp_response.rs`, replayed from
  `bookclerk-plugin-sdk`, which also pins
  `packages/plugin-sdk/scripts/fixtures/otlp-response-vectors.json` (the
  Rust outcome of every seed). The TypeScript (`test:otlp`) and Python
  (`test_otlp_outcome.py`) SDKs read the vectors to the same outcome and,
  on every run, hold the outcome's bounds over a fixed set of mutants
  derived from them with a seeded generator.
- **`notify_raise`**: byte 0 modulo 2 picks the bridge's JSON body (0) or a
  Cap'n Proto `NotifyRaiseParams` (1). The raise is accepted exactly when
  an independent restatement agrees: a local type id, at most 25 fields
  with non-blank one-line names, a printable patron id, a link path that
  starts with exactly one `/` and has no space, backslash or control
  character, a one-line group key, and an alert key exactly when the alert
  action is not `none`. An accepted raise round-trips through the codec and
  is accepted again. The shared oracle is `fuzz/oracles/notify_raise.rs`,
  replayed from `bookclerk-plugin-abi`.
- **`notify_report`**: byte 0 modulo 2 picks the bridge's JSON body (0) or a
  Cap'n Proto `NotifyReportParams` (1). The call is accepted exactly when an
  independent restatement agrees: 1 to 100 reports, each with one-line event
  and message ids within the field cap, a printable recipient key of at most
  64 bytes, and a code of at most 32 letters, digits and inner separators.
  Accepted reports round-trip through the codec and are accepted again. The
  shared oracle is `fuzz/oracles/notify_report.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`ai_run_reply`**: byte 0 modulo 3 picks a reply to a text-embedding
  run (0), a model listing (1) or a reply to a speech-to-text run (2). A
  text-embedding case carries the number of texts sent and the vector
  length the model listed ahead of an `AiRunReply` message. The reply is
  accepted exactly when an independent restatement agrees: it names no
  model, carries no speech output, carries the listed vector length and
  revision, holds exactly one vector of finite numbers per text, and its
  fallback indexes ascend strictly inside the input. An accepted reply
  splits into that many vectors, and packing them gives its bytes back. A
  speech-to-text case carries whether the model listed word times and the
  length of the audio sent. Its reply is accepted exactly when it names no
  model, carries no vectors, carries the listed revision, one line of text
  of at most 16 KiB, a well-formed language and a confidence of at most
  100 if it states them, and at most 1024 words: none unless the model
  listed word times and the text is not empty, each of 1 to 128 bytes on
  one line, ending no earlier than it starts and no later than the audio,
  and starting no earlier than the word before it. A listing is accepted
  exactly when it has at most 64 models, each id once and well formed, with
  a printable revision, well-formed languages listed once and, by task, a
  vector length from 1 to 4096 with a token limit above zero, or an audio
  limit from 1 to 60,000 milliseconds. All round-trip through the
  codec. The shared oracle is `fuzz/oracles/ai_run_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`ai_run`**: byte 0 modulo 2 picks the bridge's JSON body (0) or a
  Cap'n Proto `AiRunParams` (1). The run is accepted exactly when an
  independent restatement agrees: a model name of at most 192 bytes that is
  `@<plugin id>/<model id>` or a task alias, and input for exactly one
  task: 1 to 64 texts, none empty and none over 16 KiB, or 1 to 1,920,000
  bytes of whole 16-bit samples with a well-formed language, if any, and at
  most 64 hints of 1 to 128 bytes without control characters. A task alias
  (`@library/text-embeddings`, `@library/speech-to-text`) must be the alias
  of the input's task. An accepted name prints back as
  written, the same input under the bare model id passes the check the host
  runs before the model plugin sees it, and the run round-trips through the
  codec. The shared oracle is `fuzz/oracles/ai_run.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`bucket_request`**: byte 0 modulo 4 picks a `POST /bucket/<op>` body
  (0, byte 1 picking the operation), a key or list prefix sent in a
  well-formed body (1), a `get` or `put` query (2), or an operator folder
  and a listed key split at the first NUL (3). A key, list prefix and
  folder are accepted exactly when an independent scan of the segment
  rules agrees, and a key only when no segment has the reserved ending
  `.bookclerk-meta.json`. Every accepted key joined to a folder stays
  under it, has no dot segment and strips back to itself; a listed key
  strips to a guest key exactly when it lies under the folder with a valid rest, and joins
  back to what was listed. The shared oracle is
  `fuzz/oracles/bucket_request.rs`, replayed from `bookclerk-workerd`.
- **`metrics_data_point`**: byte 0 modulo 2 picks a `/metrics/write`
  JSON body (0) or points built from bytes, as a native guest's
  `writeDataPoints` call carries them (1). A body is accepted exactly when
  an independent reading agrees: a `serde_json::Value` walk, a strict
  base64 decoder of the oracle's own and a restatement of the limits (at
  most 250 points; per point at most 20 blobs of 16 KiB together, 20
  finite doubles and one index of at most 96 bytes). A body that names a
  key twice, which the walk cannot see, is accepted once rewritten as the
  walk read it. Accepted points equal the reading's, and built points pass
  the check exactly when the restated limits hold. The shared oracle is
  `fuzz/oracles/metrics_data_point.rs`, replayed from `bookclerk-workerd`.
- **`exponential_histogram`**: byte 0 modulo 2 picks two histograms with
  bucket budgets of their own, one merged into the other (0), or a dataset
  that takes points, starts and stops keeping exponential buckets and is
  read in both temporalities (1). A dataset case may start with enough
  series to pass the full-size budget or the series limit. The oracle keeps
  every value. The count is the sum of the weights and equals the zeros plus
  every bucket, no sign keeps more buckets than its budget, and the scale is
  no coarser than a budget made necessary. Each bucket holds the weight of
  the values between its bounds, which the oracle finds by repeated squaring
  instead of a logarithm. A snapshot has a histogram for exactly the series
  the oracle has. The shared oracle is
  `fuzz/oracles/exponential_histogram.rs`, replayed from
  `bookclerk-observability`.
- **`notify_address_body`**: the input is the `address` object. It is
  accepted exactly when an independent reading that keeps every entry,
  repeats included, finds one JSON object whose values are all strings and
  whose keys are all different, and the accepted fields are the same as
  that reading's. An accepted address written out again reads back the
  same. The shared oracle is `fuzz/oracles/notify_address_body.rs`,
  replayed from `bookclerk-plugin-abi`.
- **`browse_revision`** checks a Library reader's `since` token against the
  tokens the server could have issued for the current browse context. The
  oracle checks the complete interval of recorded changes and compares
  the exact set of candidate work IDs. A wrong context, a missed revision,
  an interval over 128 revisions or more than 200 distinct changes requires
  a fresh page. The route checks the caller's access to every candidate
  before returning any IDs. The Library replays the same oracle in
  `fuzz/oracles/browse_revision.rs`.
- **`library_search_query`** takes the whole input as the text a person
  typed. Any text must stay within the word limits and search a fixed
  six-book index without an error. For lowercase words and `-word`, a
  naive reading of the books' titles, authors and descriptions says which
  books must be found and which must be left out. `bookclerk-search` replays
  the same oracle.
- **`linked_works_page`** selects one of the six Library sorts, a page size,
  an ownership filter and a sequence of works before the first newline.
  After the newline, optional bytes supply a caller's JSON cursor.
  The oracle checks every page and continuation against independently
  specified sort keys, including tied titles, series positions and
  editions with different lengths. It checks that a valid external cursor
  resumes strictly after its key and rejects malformed or wrong-sort cursors.
  An initial `@` selects the attachment check. It compares the response with
  a scan of local work IDs, including each selected work's full set of editions.
  Empty fields and repeated IDs add no results. Unknown IDs count toward the
  200-ID limit. The first byte after `@` sets the inventory size and the rest
  supplies the raw comma-separated selection.
  A leading `?` selects the raw search query. A NUL after the query may
  introduce two editions with mutable title, subtitle, author, narrator,
  series and product ID fields. The search oracle uses the browser's
  expression with ECMAScript whitespace. It compares matching works and
  one-result pages against an independent scan of the fixture columns.
  The control plane replays the same target and verifies the expected work sets
  recorded in the named search seeds.
- **`local_wake_request`**: the input is the request body, which any
  direct loopback caller can send (the route's JSON extractor reads it
  before the token check). It is accepted exactly when it is one JSON
  object whose only key, written once, is `topics`, an array of strings each
  naming a topic (`jobs`, `events`, `deliveries`, `control`, `links`, `person`), as
  an untyped reading of the JSON and the oracle's own name table agree;
  an accepted body yields exactly the named topics. The shared oracle is
  `fuzz/oracles/local_wake_request.rs`, replayed from `bookclerk-library-schema`.
- **`local_access`**: the input is a byte for the peer's address, header
  lines, an empty line and the auth password. The caller is on this computer
  exactly when the peer is a loopback address, no header is one a proxy adds
  and the one `Host` is `localhost`, `127.0.0.1` or a bracketed IPv6 loopback
  address with at most a port. The copy of a key the auth password wraps is
  given exactly for that password, wherever the caller is, and the copy of
  any other key exactly on this computer. The shared oracle is
  `fuzz/oracles/local_access.rs`, replayed from `bookclerk-secrets`.
- **`local_identity`**: the input is read twice, as the challenge a local
  caller sends the daemon and as the answer the CLI gets from whatever
  listens on the daemon's port. A challenge is accepted exactly when it is
  64 lowercase hex digits. An answer is accepted exactly when it is at most
  1024 bytes of JSON whose `proof` is the known answer the oracle holds,
  worked out apart from the code under test, and it is refused for another
  key, challenge, address or port. The shared oracle is
  `fuzz/oracles/local_identity.rs`, replayed from `bookclerk-secrets`.
- **`entity_browse_cursor`**: the input is the token. It is accepted
  exactly when it is at most 2048 bytes of unpadded base64url whose bytes
  are one JSON object with the key `id` and at most `name_key` besides
  (a page leaves out a name key too long for a token, and the next page
  reads it again from the row), each written once, each a string of at
  most 1024 bytes with no U+0000, as
  the oracle's own base64url decoder and an untyped reading of the JSON
  agree. An accepted token re-encodes to one that decodes to the same
  cursor. The token is also read as a taste page's, for a fixed page key:
  accepted exactly when `name_key` is a `u64` in canonical decimal, a
  colon and that key, as the oracle's digit by digit reading agrees, and
  told apart from one of another page. The shared oracle is
  `fuzz/oracles/entity_browse_cursor.rs`,
  replayed from `bookclerk-library`.
- **`notify_cursor`**: the input is the token. It is accepted exactly
  when it is at most 512 bytes of unpadded base64url whose bytes are one
  JSON object with exactly the keys `created_at` and `id`, each written
  once, each a string of at most 128 bytes with no U+0000, as the
  oracle's own base64url
  decoder and an untyped reading of the JSON agree. An accepted token
  re-encodes to one that decodes to the same cursor. The shared oracle is
  `fuzz/oracles/notify_cursor.rs`, replayed from `bookclerk-library`.
- **`unsubscribe_token`**: the input is the token. It opens only when an
  independent HMAC-SHA256 re-signing of the scope it names (straight from
  the `hmac` crate) reproduces it byte for byte, so no other spelling,
  version, shortened tag or foreign key turns a notification off; an
  opened scope has a positive patron and a routed type id, decided by the
  oracle byte by byte, and never opens under a second key. From its second
  byte on the input is also a scope (issue time, patron, destination,
  type) to mint and round-trip, and the one-click body under the content
  type its first byte picks: a form body is one exactly when one of its
  `&`-separated pairs is `List-Unsubscribe=One-Click`. The shared oracle is
  `fuzz/oracles/unsubscribe_token.rs`, replayed from `bookclerk-library`.
- **`event_consent`**: five lines (event type, publisher, account, approved
  scopes, asked scopes as `<scope>=<event>,…`), then the payload. The model
  reads the scope names only. An event passes when its area is approved, and
  names someone only when `.identity` is approved too and was asked for that
  very event. Without it, the payload loses the keys that name someone and
  the account in free text, and keeps everything else.
- **`event_read`**: byte 0 modulo 4 picks a `/events/read` JSON body (0),
  a bare cursor (1), or a Cap'n Proto `EventReadRequest` (2) or
  `EventReadPage` (3). The body parser accepts exactly the JSON objects whose
  keys are request fields, and an accepted request round-trips through
  JSON. Validation against a fixed consent agrees with an independent
  restatement of every rule: the error code, or the resolved start, types
  and limit. The cursor decoder accepts exactly the canonical cursors a
  hand-written decoder accepts, and an accepted cursor re-encodes to the
  same text. A Cap'n Proto request or page that the RPC codec accepts
  survives `write` then `read` unchanged and stays inside the cursor and
  list bounds. The shared oracle is `fuzz/oracles/event_read.rs`, replayed
  from `bookclerk-plugin-abi`.
- **`delete_if_match`** reads a Cap’n Proto request containing a key and
  an object identity. The oracle checks both wire fields independently
  for nonempty UTF-8 and compares their exact values after a round trip.
  The ABI crate replays the seeds through a local RPC server and counts
  delegate calls. Empty or invalid UTF-8 fields must cause zero calls.
- **`sized_body`**: byte 0 sets whether the read fails at the end of the
  body (bit 0), whether the body stalls before each piece (bit 1) and
  whether the limit counts down from `u64::MAX` (bit 2); then the piece
  length less one, a `u16` limit and a `u64` size, both
  little-endian; the rest is the body. The body comes back whole exactly
  when it is as long as the size says and within the limit; otherwise the
  error is the one an independent statement of the rules gives. A size over
  the limit reads nothing, and no read takes more than one byte past the
  limit. The shared oracle is `fuzz/oracles/sized_body.rs`, replayed from
  `bookclerk-storage`.
- **`storage_reply`**: byte 0 modulo 7 picks a Cap'n Proto `moveMany`
  page (0), `deleteMany` result (1), `headMany` result (2), `changes` page
  (3), hinted `list` page (4), `translateKeys` result (5) or streamed `put`
  result (6). A decoded reply survives encode then
  decode unchanged, and each validator accepts the reply, against a fixed
  request, exactly when an independent restatement of its rules does: one
  outcome per sent key in order, prefix pages under the prefix with a
  cursor that advances, change pages within the page and cursor bounds,
  and one translated key per host key, each relative, at most 4096 bytes,
  with no control characters and no empty, `.` or `..` segment. A
  per-key error whose code is unreadable decodes as an `unknown` failure,
  never as success. A `put` result's `conditionCheckedFirst` decodes
  exactly as the raw message carries it, so a probed write never reads as
  atomic. The shared oracle is `fuzz/oracles/storage_reply.rs`,
  replayed from `bookclerk-plugin-abi`.
- **`provision_reply`**: byte 0 bit 0 picks the form (clear: a Cap'n
  Proto `ProvisionReply`; set: NUL-separated settings JSON, credential
  pairs up to `--`, then summary lines) and bit 1 whether the run had a
  grant token. Decoding and checking never panic and answer the same
  twice, and a decoded reply round-trips. An accepted answer stores only
  declared, distinct keys whose values agree with an independent
  `serde_json::Value` read: settings are short single-line strings,
  numbers or booleans; credentials are non-empty, single-line, trimmed and
  within 1,024 bytes, at most 16; the summary is at most 8 lines of 200
  bytes; and no credential or grant token appears in a setting or summary
  line. A refusal names a key that really breaks the rule it reports. The
  shared oracle is `fuzz/oracles/provision_reply.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`socket_request`**: byte 0 modulo 3 picks a socket URL (0), a Cap'n
  Proto `SocketConnectRequest` (1) or a `SocketMessage` (2). Every URL the
  parser accepts is one a WHATWG URL parser (the `url` crate) reads as the
  same scheme, host and port with no credentials or fragment, so the
  network grant and the connection can't disagree about the target.
  Connect validation accepts exactly the requests whose URL parses and
  that an independent restatement of the header, subprotocol, heartbeat,
  attachment and server name rules accepts; heartbeat matching answers exactly the
  frames equal to a declared request; delivery checks agree with the
  restated id, frame and attachment bounds; and a decoded message
  survives `write` then `read` unchanged. The shared oracle is
  `fuzz/oracles/socket_request.rs`, replayed from `bookclerk-plugin-abi`.
- **`origin_request`**: byte 0 modulo 6 picks a framed `POST /origin/fetch`
  body (0), a request head's JSON (1), a response head's JSON (2), an
  ingress origin (3), a `POST /origin/connect` body (4) or an upgrade
  refusal's JSON (5). Splitting waits for more bytes exactly while the frame
  is incomplete, refuses exactly the declared lengths past the head cap, and
  otherwise returns the declared head and every byte after it, so the
  request body starts at the right byte and a plugin can't make the host
  buffer without bound. A request head is accepted exactly when an
  independent restatement of the method, origin-form target, header and
  client-address rules holds; an accepted head keeps its method, target and
  client, drops exactly `host` and the forwarding fields, and frames back to
  itself. Response heads agree with the restated status and header rules.
  An origin is accepted exactly when the restated host-name rules hold, and
  a WHATWG URL parser (the `url` crate) reads every accepted origin as
  `https` and the same host with no port, user info, path, query or
  fragment. A connect body is accepted exactly when its head passes the
  restated request rules, its method is `GET` and its attachment is
  base64 of at most 2 KiB; an accepted upgrade keeps every field but the
  handshake ones (`sec-websocket-key`, `-version`, `-extensions`,
  `-accept`). A refusal is accepted exactly when its status is 200 to 599,
  its headers pass the response rules and its body is at most 64 KiB. The
  shared oracle is `fuzz/oracles/origin_request.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`accept_language`**: the input is the header as UTF-8 (other bytes
  never reach the reader). The answer is `None` or one of the eleven
  Audible marketplaces, and it equals an independent table walk: the
  first comma-separated tag (weight ignored, subtags split on `-` or `_`)
  whose first two-letter alphabetic subtag after the language is a known
  region, or else whose language is a known language. The shared oracle
  is `fuzz/oracles/accept_language.rs`, replayed from
  `bookclerk-audible-catalog`.
- **`sign_in_answer`**: byte 0 modulo 5 picks a browser request target
  (0), a URL the storefront sends the browser to (1), the storefront's
  `SignInResponse` as JSON (2), browser header lines (3) or a submitted
  body (4), all against a fixed sign-in path. A target is accepted exactly when an independent
  restatement holds (the path, then nothing, `/` or `?`; no `.`, `..`,
  `%` or backslash before the query; at most 8 KiB), and a WHATWG URL
  parser (the `url` crate) resolves every accepted target against the
  library's origin to the sign-in path or below it. A URL is accepted
  exactly when it is such a target or a restated `https://` URL, and every
  accepted absolute URL the `url` crate parses is `https` with no user
  name or password. A response is accepted exactly when the restated
  status, size, count and syntax rules hold, and keeps its status, body,
  form and exactly its `content-type` and `location` fields. A form is
  accepted exactly when the restated form rules hold: at most one, posting
  under the sign-in path, with bounded plain text, plainly and uniquely
  named fields, options on `choice` fields alone and no prefilled
  password. Forwarded request
  headers are an in-order subset of the browser's within the caps, and
  never a credential, the authority, forwarding or connection field. A
  body is read as the library's own form exactly when a restated
  URL-encoded reading finds a credential field; every password handed on is
  one the library was told to check, and none is handed on when the second
  button was used. The
  shared oracle is `fuzz/oracles/sign_in_answer.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`sign_in_visit`**: the input is a request as lines: the method, the
  target, then `name:value` header fields. Each request is settled as the
  starter's and as somebody else's, against an independent restatement.
  Without the sign-in's page cookie, somebody else's browser never gets an
  answer that could be shown as a page: the request is refused, or, for a
  form from an opaque origin, its answer is withheld. A withheld answer
  opens for a `GET` of its own target with the cookie and for nothing
  else. Only the starter's browser is given the cookie. The shared oracle
  is `fuzz/oracles/sign_in_visit.rs`, replayed from
  `bookclerk-integrations`.
- **`socket_broker`**: the input is a script of operations on the broker's
  socket table (connect requests, handshake outcomes, frames and closes
  from the server, sends, attachments, heartbeats and closes from the
  plugin, and time passing), checked
  against an independent model. The table never holds more than 8
  sockets, pending ones included; ids are valid and never reused; a frame
  from the server is answered by the broker exactly when it equals a
  declared request, asks for a beat or acknowledges one exactly when it
  matches the plugin's matchers, closes the socket with 1009 exactly when it is over
  the frame cap, and is otherwise delivered with the socket's current
  attachment; nothing reaches the plugin for a pending or ended socket; a
  beat goes out only when due, and an unacknowledged one ends the socket
  with 1006; a socket is reported closed once, with its last attachment; and the
  listing matches the model. The shared oracle is
  `fuzz/oracles/socket_broker.rs`, replayed from `bookclerk-workerd`.
- **`socket_route`**: the first byte picks the operation and the rest is
  the JSON body. An unknown operation is refused as not found, and nothing
  else is; a body that is not a JSON object, or that carries a field the
  operation does not define, is refused as invalid; every accepted call is
  inside restated ABI rules (socket ids, frame and attachment sizes, close
  codes and reasons, and the connect checks the broker applies); and an
  accepted call written back out in the route's form parses the same way.
  The shared oracle is `fuzz/oracles/socket_route.rs`, replayed from
  `bookclerk-workerd`.
- **`webhook_route`**: the first byte picks the operation and the rest is
  the JSON body. An unknown operation is refused as not found, and nothing
  else is; a body that is not a JSON object, or that carries a field the
  operation does not define, is refused as invalid; every accepted call is
  inside restated ABI rules (names, batch size, visibility timeout, lease
  ids, list sizes, no lease both acknowledged and retried); and an
  accepted call written back out in the route's form parses the same way.
  The shared oracle is `fuzz/oracles/webhook_route.rs`, replayed from
  `bookclerk-workerd`.
- **`webhook_message`**: byte 0 picks a pull request, an ack request, a
  delivery, a request to answer or an answer, and the rest is the Cap'n Proto message. What decodes
  re-encodes to an equal value, and the host's pull, ack and answer checks
  accept a message exactly when it is inside the rules the oracle restates. The
  shared oracle is `fuzz/oracles/webhook_message.rs`, replayed from
  `bookclerk-plugin-abi`.
- **`webhook_request`**: byte 0 picks the row's signature rule and whether
  the oracle adds a correct signature; the rest is the secret or key, the
  body and header pairs. A body over the cap is refused as too large before
  anything else; a signed row without a secret is unavailable; a signed
  request is accepted only when its one signature header carries the
  HMAC-SHA256 the oracle computes from SHA-256 alone (RFC 2104), or an
  Ed25519 signature that a second library verifies over the timestamp and
  the body with a timestamp inside the tolerance, and the
  correct signature is accepted unless a header repeats or is malformed;
  and the kept headers are exactly the ones sent among `content-type` and
  the row's list, unchanged and well formed. The shared oracle is
  `fuzz/oracles/webhook_request.rs`, replayed from `bookclerk-workerd`.
- **`guest_read_relay`**: a binding read's frames, fed in chunks of any
  size through the streaming decoder and `GuestReadRelay`, are accepted
  exactly when decoding the whole stream and validating and unwrapping
  it inline accepts it, under small and large byte budgets alike, and give the same
  guest reply; where a clean
  stream is refused both report the same code, except that the relay may
  report a conflicting prior receipt first. The shared oracle is
  `fuzz/oracles/guest_read_relay.rs`, replayed from `bookclerk-library-schema`.
- **`guest_sql_authz`**: every table, column, function and schema action
  that SQLite's own authorizer reports for an admitted statement is inside
  the policy, and SQLite compiles every admitted `CREATE` and `DROP`
  statement, except where the refusal depends on the tables that exist
  (a missing table, a name already taken) or on SQLite's own depth
  limits. The statement as the PostgreSQL adapter lowers it is also read
  by PostgreSQL's own lexical rules (`fuzz/oracles/sql_words.rs`: escape and
  dollar-quoted strings, nested comments, line ends): it may hold no word
  that SQLite's rules don't find in the guest's text, apart from those the
  lowering writes. The shared oracle is `fuzz/oracles/guest_sql_authz.rs`,
  replayed from `bookclerk-library`. The `postgres` check also runs the
  admitted seeds on a real server, under a role that holds only the
  policy's grants.
- **`mux_peer`**: the link settles within a bound once the peer's bytes
  end, delivers no more than the peer sent, accepts no more streams than
  the peer could open, and leaves no task behind. The shared oracle is
  `fuzz/oracles/mux_peer.rs`, replayed from `bookclerk-plugin-sdk`.
- **`library_resolve`**: decodes up to 64 listings from small pools of
  titles, authors and identifiers, so they collide, and records each one
  into an in-memory catalog, either held or as a catalog listing (a store
  answer nobody holds). A catalog listing is placed exactly where a scan
  holding it would be (same listing, edition, link and work reason as the
  held plan on the same rows), passes the same placement checks as a held
  listing, never gains a holding and never announces a holding or its own
  new link. After every step one strong identifier maps
  to one edition; a weak identifier alone never joins editions of
  another media kind, work kind or an incompatible expression; strong
  identifiers naming different editions are never merged and the conflict
  is recorded; a work found by identifier or text match has the listing's
  kind, and an episode's work shares its show. Resolving any listing
  again changes nothing, except that an episode recorded before its show
  gains the show once, and a work stored without a matcher key gains one
  once no other work holds it. The same input is replayed with some
  listings as outside word (a patron's branch, a wish): those change no work,
  identifier, credit or series the library vouches for, and two of the
  library's own listings share a vouched work only when what the library
  said itself ties them. The oracles are
  `bookclerk_resolve::fuzzing::run_case` and `run_reporters_case`, replayed
  from `bookclerk-resolve`; `bookclerk-library` replays random inputs against
  its SQL and compares the stored rows with the in-memory ones.
- **`book_title`**: two titles and positions of one series. Whether they
  name one book does not depend on their order; a box set (its phrases are
  restated in the oracle) is never one book with anything; a title is never
  one book with itself marked as a part (with a Roman number or none that
  can be read as well), another part, a box set or a dramatisation; two parts
  of it, or two volumes of a dramatisation, are two books whatever else the
  title says; two different notes in parentheses make two books; two ASCII titles that are
  one book share a word; and a position is a number the label spells, or
  several, with a range only where the label has a mark or word for one. The shared oracle is `fuzz/oracles/book_title.rs`, replayed
  from `bookclerk-resolve`.
- **`node_frame`**: an accepted frame is within the size limit and the
  frame version, and serializes and parses back to an equal frame (unless
  its serialized text grows past the limit, as `1e9` written out does). Every
  call number in `acquire.targets` is 1 to 16 ASCII letters and digits,
  checked byte by byte, and every target whose destination list passes
  its validator names only destinations its plan lists, each once and in
  the plan's order. A `catalog.ask` or `catalog.found` that passes
  its validator names at most 100 works, each once, by plain correlation
  keys; its identifiers are plain ASCII with a marketplace exactly on an
  ASIN, and each answer lists 1 to 8 distinct editions with a title. A
  `requests.claimed` that passes its validator holds at most 16 requests,
  each job once, with a valid work and a plain store and product id, and
  a `requests.finish` that passes its validator names a plain job id
  and a positive generation. A
  `window.page` that passes its validator carries at most 100 works, each
  once, with plain identifiers, 1 to 8 distinct editions with a title,
  each owned, or reachable and then neither the person's nor with a copy,
  a copy (where one is stated) with a lowercase media type, a
  bitrate of 1 to 20000 kbit/s, a short lowercase source store and a
  plain version, and a plain next cursor (up to 64 letters, digits and `-`)
  sorting past the one asked with. A `deployments` page that passes its
  validator lists deployment ids in strictly rising byte order, each past
  the cursor asked with, and a next cursor past that cursor and not before
  the last entry. A `scan.removed` or
  `scan.pass_end` that passes its validator names an account and carries
  at most 500 product ids, each non-blank, at most 512 bytes and free of
  control characters, or a sync token of at most 4096 bytes with no
  control characters. A file of a `catalog.offer`
  that passes its validator is a well-formed copy file (as a
  `copy.offer`'s), states a probe only with a bitrate of at most
  20,000 kbps and a plain store id, and with at most 32 streams of
  distinct tracks and at most one default, each with a language code of
  at most 35 bytes, a lowercase role and codec name of at most 16 bytes,
  a bitrate of at most 20,000 kbps and a running time of at most 1,000
  hours where stated (a `copy.offer`'s and a `copy.granted`'s probes
  alike), and names a title by a well-formed
  store, product id and marketplace. A file of a `catalog.sync` title that
  passes its validator carries a content version of at most 128 bytes with
  no control byte, when it carries one. A `copy.grant` that passes its
  validator names a plain store id, a lowercase marketplace and a product
  id with no control characters or outer whitespace, and at most 16
  languages of the same shape as a stream's. A `copy.granted`
  that passes its validator carries a lowercase hyphenated UUID as its
  copy id, a token of 1 to 1024 base64url characters, a life of one
  second to a day, and 1 to 1000 files with distinct relative names
  (at most 512 bytes, no `.` or `..` segment, backslash, control
  character or drive prefix), each at most 1 TiB, exactly one of them the
  primary audio, and only the primary audio (track 1) and parts carry a
  track, every one of them numbered 1 to n when the copy has parts. A
  `copy.offer` that passes its validator names a holding id of 1 to 128
  bytes with no control character and 1 to 512 files under the same name
  and track rules, each at most 8 GiB with a lowercase hex SHA-256; only
  the primary audio (of a `catalog.offer` too) lists chapters, at most
  2000, each with a title of 1 to 512 bytes that is not blank and has no
  control character and a start of at most 1,000 hours, never before the
  chapter above it, with at most 64 KiB of titles together. The
  `copy_*` seeds' names say whether the receiver takes
  the frame, and the replay test checks each against its name. An
  `accounts.refresh_wanted` that passes its validator names at most 256
  accounts, each once, with a plugin key and account id of 1 to 256 bytes
  free of control characters. Seeds cover `accounts.update` (with and without `keeps_own`), `accounts.updated` (with a `reconcile` answer),
  `accounts.refresh_requests`, `accounts.refresh_wanted` (one with a
  duplicate and one with a control character),
  `scan.removed`, `scan.pass_end`, a `work` frame with scan tokens,
  `deployments.list` and `acquire.plan` with and without a cursor, paged
  and out-of-order `deployments`, `release` with the old `resumed` flag
  (ignored), and `acquire.targets` with a destination subset, an empty list, a list
  that does not fit its plan, and no targets with a `next` cursor. The shared oracle is `fuzz/oracles/node_frame.rs`,
  replayed from `bookclerk-node-proto`.
- **`node_account_bundle`**: an accepted bundle is within the size limit,
  has the bundle version and names the library and node it was opened
  for. It carries at most the account and secret limits; every text field
  is non-empty, within its limit, free of control characters and
  surrounding whitespace; every secret is 1 byte to its limit; no account,
  and no secret within an account, repeats. These are checked character by
  character in the oracle, not through the parser's own rule. An accepted
  bundle serializes and parses back to an equal bundle. The shared oracle
  is `fuzz/oracles/node_account_bundle.rs`, replayed from
  `bookclerk-node-proto`.
- **`shared_branch_bootstrap`**: an accepted bootstrap is within the size
  limit, has the bootstrap version, names the library and node it was
  opened for, and carries a 32-byte DEK. A credential secret and a
  PostgreSQL URL are 1 byte to their limit of UTF-8 with no whitespace or
  control character, a credential id is 1 byte to its limit of ASCII
  letters, digits, `-` and `_`, and a PostgreSQL bootstrap never carries a
  separate credential, checked in the oracle rather than through the
  parser's own rule. An accepted bootstrap serializes and parses back to an equal
  one. The shared oracle is `fuzz/oracles/shared_branch_bootstrap.rs`,
  replayed from `bookclerk-node-proto`.
- **`plan_authz`**: decodes a small library (store accounts on two plugins
  whose ids and labels collide, who each is linked to, library rows and
  plugin instances) and one Member's scan, acquire or fill request, or the
  operator's fill request, into an
  in-memory database, then plans it. Every planned job names an account,
  and every account its needle reaches at run time (id or label, ignoring
  ASCII case, or only the exact id when the job says so, within the pinned
  instance's plugin) is linked to that
  Member, checked against the oracle's own model rather than the planner's
  queries. A fill's jobs only copy and name exactly the titles asked for: a
  list of blank ids is refused, never widened into the whole library. The
  operator's fill is one job per title. A refusal is `Forbidden` or
  `Invalid`. The shared oracle is
  `fuzz/oracles/plan_authz.rs`, replayed from `bookclerk-control-plane`.
- **`clerk_authorization`**: reads the header value byte by byte. It
  yields a token exactly when it is the scheme `Bookclerk-Clerk` in any
  ASCII case, one space, and 43 characters from `A-Z`, `a-z`, `0-9`, `-`
  and `_`, with nothing else, and the token is those 43 bytes. The shared
  oracle is `fuzz/oracles/clerk_authorization.rs`, replayed from
  `bookclerk-node-proto`.
- **`clerk_authorize`**: reads the query as form-encoded pairs. It
  parses exactly when no parameter repeats and `client_id`,
  `redirect_uri`, `response_type` and `code_challenge` are present, and
  each field is the decoded value sent. It is accepted exactly when the
  client is `bookclerk-clerk`, the response type is `code`, the
  challenge is S256 with 43 base64url characters, the scope is
  `library:member` or `person:sync` (exactly one, surrounding whitespace
  trimmed), the redirect URI is `https` with a host or `http` on
  a loopback address or `localhost` (no user info, no fragment), the
  clerk name is 1 to 64 bytes, not blank and without control
  characters, and any state is at most 512 bytes without control
  characters. The shared oracle is `fuzz/oracles/clerk_authorize.rs`,
  replayed from `bookclerk-node-proto`.
- **`branch_authorize`**: like `clerk_authorize`, for the branch client. It
  is accepted exactly when the client, the response type, the challenge and
  the `node:enroll` scope are the ones a branch sends, the redirect URI is
  `https` or a loopback `http` address, and the branch name and state are
  within their limits. The shared oracle is
  `fuzz/oracles/branch_authorize.rs`, replayed from `bookclerk-node-proto`.
- **`id_token`**: the first byte picks what the provider sent. For a header
  and claims, the oracle signs them with the test key, so the fuzzer
  reaches the checks behind the signature: a token is accepted only when
  its algorithm is one the provider listed and never `none` or a shared
  secret, and its issuer, audience, nonce and expiry are the expected ones,
  read again from the JSON. A whole token is accepted only when it is the
  one the test key signed, and a key set only when it holds that key. A
  discovery document counts only when it names the issuer it was asked for.
  The shared oracle is `fuzz/oracles/id_token.rs`, replayed from
  `bookclerk-oidc`, whose test generates the signed seeds.
- **`sign_in_profile`**: the first byte picks the provider and the lines
  after it are its answers. The account id is the one the provider sent and
  never empty. An email is used only when the same answer says it is
  verified, never the one Apple's form carries. A picture is an `https`
  address, a Discord avatar stays on Discord's image host, and every role is a
  text the claims list. The shared oracle is
  `fuzz/oracles/sign_in_profile.rs`, replayed from `bookclerk-oidc`.
- **`clerk_token_request`**: the first byte picks the stored code (the
  clerk's, the branch client's, or one with the `plain` method) and
  the rest is the body. The body parses exactly when it is one JSON
  object with no repeated keys and exactly the string keys `code`,
  `code_verifier` and `redirect_uri`, and each field is the value sent.
  The exchange matches exactly when the code is the clerk's, the
  method is S256, the redirect URI is the stored one, and the trimmed
  verifier is not empty and hashes to the stored challenge (checked
  against RFC 7636's example pair). The shared oracle is
  `fuzz/oracles/clerk_token_request.rs`, replayed from
  `bookclerk-node-proto`.
- **`node_enroll`**: the first byte picks the input. An invite token (`t`)
  is accepted exactly when it has the version tag, a link id, a secret, a
  valid library key and at most one certificate pin, and it is written back
  as the same text. The body that redeems an invite (`i`) or a sign-in
  (`o`) parses exactly when it is one object with no key written twice at
  any depth and only its own keys, each of its own type. A library's `info`
  (`l`) is accepted only with a library key, spelled exactly as the text
  spells it. A library's answer to a sign-in (anything else) verifies only
  with the signature the library itself makes for that library, node,
  connection type, sealed parts and node keys. No `Debug` text shows a
  secret, a code or a verifier. The shared oracle is
  `fuzz/oracles/node_enroll.rs`, replayed from `bookclerk-node-proto`.
- **`branch_confirm_request`**: the first byte picks the body (`i` for an
  invite, `c` for confirming a branch that already joined, anything else for
  one second factor), checked against the body
  read as an untyped JSON value. Each must be one object in which no key is
  written twice at any depth. An invite has no keys besides `user_id` and
  `ttl_secs` (whole numbers or `null`), `label` (a string) and `step_up` (a
  second factor or `null`). A confirmation has `node_id`, a string, and at
  most `step_up` besides. A second factor is `method` `totp` with exactly
  `code`, a string, or `method` `passkey` with exactly `challenge_id`, a
  string, and `credential`, an object WebAuthn's own type reads. The parsed
  values equal the ones written, and the second factor's `Debug` text shows
  no code or credential. The shared oracle is `fuzz/oracles/branch_confirm_request.rs`, replayed from
  `bookclerk-node-proto`.
- **`patron_link_request`**: the first byte picks the body (`l` for
  start or unlink, `c` for the callback), checked against the body read
  as an untyped JSON value. Each must be at most 4 KiB and one object
  with no key written twice. A start or unlink body has only
  `library_id`, a string whose trimmed text is 1 to 128 ASCII letters,
  digits, `-`, `_`, `.` or `:`, and the trimmed text is kept. A
  callback body has no keys besides `code` and `state` (strings) and
  `error` (a string or `null`), each kept as sent. The shared oracle is
  `fuzz/oracles/patron_link_request.rs`, replayed from
  `bookclerk-node-proto`.
- **`clerk_token_answer`**: the input is the answer body, checked
  against the body read as an untyped JSON value. It parses exactly when
  it is at most 8 KiB and one object, no field it reads is written twice,
  `token` is 43 base64url characters, `library_id` is a library id,
  `user.id` is a positive integer, `user.display_name` (optional) is at
  most 128 bytes with no control characters, and `idle_secs` is from 1
  second to a year; other keys are ignored, and each field is the value
  sent. The shared oracle is `fuzz/oracles/clerk_token_answer.rs`,
  replayed from `bookclerk-node-proto`.
- **`clerk_stores_answer`**: the input is the answer body, read by both
  parsers and checked against the body read as a JSON tree that keeps
  repeated keys. It parses exactly when it is at most 128 KiB and one
  object whose known fields are each written once with a value of their
  kind; a list has at most 64 stores with distinct ids and 128 accounts,
  all text shown is 1 to 256 bytes with no control characters, and a
  sign-in page's path is `/api/portal/sign-in/` and 32 lowercase
  hexadecimal digits, so it never leaves the library's origin. Other keys
  are ignored, and each field is the value sent. The shared oracle is
  `fuzz/oracles/clerk_stores_answer.rs`, replayed from
  `bookclerk-node-proto`.
- **`clerk_store_request`**: the input is the request body, read by both
  parsers and checked against the body read as a list of keys and values
  that keeps repeated keys. It parses exactly when it is at most 16 KiB and
  one object with exactly the request's fields, each written once: `store`
  is a store id, `app` a boolean, and `email` and `password` 1 to 1024
  bytes. Each field is the value sent. The shared oracle is
  `fuzz/oracles/clerk_store_request.rs`, replayed from
  `bookclerk-node-proto`.
- **`copy_range`**: the input is the file's size (eight bytes, big
  endian) and then the header as sent. A part the parser answers lies
  inside the file (at least one byte, ending at or before the end), so a
  read never passes the file; only a header that is `bytes=`, digits and
  exactly one `-` gets a part or "unsatisfiable", and anything else gets
  the whole file; and the answer equals the one the oracle works out by
  reading the header a second way (digits folded into a wide integer).
  Seeds named `part-*` must parse as a part and the others must not. The
  shared oracle is `fuzz/oracles/copy_range.rs`, replayed from
  `bookclerk-node-proto`.
- **`upload_part`**: the input is the file's declared size (eight bytes,
  big endian) and then the header as sent. A part the parser answers lies
  inside the file (at least one byte, ending at or before the end), so the
  owner never writes past the declared size; only `bytes <first>-<last>/<size>`
  with canonical decimal numbers and the declared size is a part, and
  only `bytes */<size>` a status query, so each has one spelling (the
  answer names the header back exactly); and the answer equals the one
  the oracle works out by reading the header a second way (digits
  folded into a wide integer). Seeds named `part-*` must parse as a
  part, `status-*` as a status query, and the others must be refused.
  The shared oracle is `fuzz/oracles/upload_part.rs`, replayed from
  `bookclerk-node-proto`.
- **`tunnel_policy`**: the input is one byte choosing the exposure (even:
  branches, odd: the whole library) and then the path as sent. The
  normalized path is what the router matches (one leading slash, no
  trailing slash) and normalizing it again changes nothing; the
  operator-only paths are refused under both exposures; the whole-library
  exposure refuses nothing else; and the answer equals the one the oracle
  works out by comparing path segments rather than string prefixes. Seeds
  named `served-*` must be served, `operator-*` refused as operator-only,
  and `refused-*` refused as not exposed. The shared oracle is
  `fuzz/oracles/tunnel_policy.rs`, replayed from `bookclerk-node-proto`.
- **`copy_answer`**: the input is the byte the reader asked to resume
  from and the file's size (eight bytes each, big endian) and then the
  answer as received: the head, the blank line that ends it (CRLF CRLF)
  and, if a seed wants them, first bytes of the body. A seed whose head
  has no blank line after it is read as an answer that has not ended, and
  is refused. The head ends before the first blank line, which the oracle
  finds by a second scan one byte at a time; it is refused when that is
  past 16 KiB; and every shorter run of the same bytes finds the same
  head once it holds the blank line and none before, so where the
  library's writes fall never moves a byte between the head and the
  file. A body the parser
  answers ends exactly at the file's end and starts at byte 0 or at the
  byte asked for, and only a `206` starts above 0, so a reader never
  writes past the size the grant stated or leaves a gap. A head is
  refused when it is not printable ASCII lines ended by
  CRLF, has no `HTTP/1.0` or `HTTP/1.1` status line with a status from
  100 to 599, has a header line without a colon or whose name is not an
  HTTP token, states a
  transfer encoding, or repeats or misstates `Content-Length` or
  `Content-Range`; a `200` is a body exactly when its length is the
  file's size and it states no range; a `206` exactly when a byte inside
  the file was asked for and the range and length are that byte to the
  end; a `416` that states a range must state `bytes */<size>`; every
  other status is an answer without file bytes. The answer
  equals the one the oracle works out by reading the head a second way
  (bytes compared one by one, digits folded into a wide integer). Seeds
  named `body-*` and `status-*` must parse as that and the others must be
  refused. The shared oracle is `fuzz/oracles/copy_answer.rs`, replayed
  from `bookclerk-node-proto`.
- **`clerk_socket_frame`**: the first byte picks the direction (even:
  clerk to library; odd: library to clerk) and the rest is the frame,
  checked against the frame read as an untyped JSON value. A clerk frame
  parses exactly when it is at most 64 KiB, one object with no repeated
  keys and `v` the integer 1, and is `books` with `after` (a
  cursor string: empty, or up to 64 letters, digits and `-`) and no
  listing field, `copy.grant` with a well-formed `store`, `product_id`
  and optional `marketplace`, at most 16 well-formed `languages` and no
  `after`, or `person.push` (a
  `clerk` id of 1 to 64 letters, digits, `-` and `_` and at most 500
  `records`) or `person.pull` (a `clerk` id and an integer `cursor`). A library frame is refused when it is not one
  object, repeats a key, has another `v` or an unknown `type`, or carries
  another type's field; `hello` and `changed` parse exactly when `topics`
  holds at most 16 well-formed names, and keep only the ones the clerk
  knows; `error` parses exactly for a known `code`; `person.applied`
  parses exactly with two 32-bit counts, `person.records` with at most
  500 records, an integer `cursor` and a boolean `more`; an accepted
  `books.page` passes `window_page_problem`; `copy.granted` parses
  exactly when its listing is well formed, `copy_id` is a lowercase UUID,
  `token` is 1 to 1024 base64url characters, the life is 1 to 86 400
  seconds, `copy` is present and well formed
  (`WindowCopy::is_well_formed`), and the files are 1 to 1000 well-formed files with distinct
  names and exactly one primary audio, in a well-formed playing order
  (only the primary audio and parts numbered, 1 to n). Every accepted frame
  round-trips through its encoder, unless the encoded text is over the
  size limit. Which scope may ask an accepted clerk frame
  (`ClerkScope::allows`, the library's `out_of_scope` check) follows its
  `type`: a library card any frame, a patron link only `person.push`,
  `person.pull` and `discover.feed`; a patron link hears only the
  `person` topic. The shared oracle is
  `fuzz/oracles/clerk_socket_frame.rs`, replayed from
  `bookclerk-node-proto`.
- **`instance_config`**: the first byte picks the path, against a fixed
  schema with a string `name` and a table `mappings` (`library` required,
  `prefix`, `watch` with a default, `mode` an enum). The settings object
  is read as an untyped JSON value and accepted exactly when every key is
  declared and every value fits its kind, rows included, with strings of
  at most 1024 bytes and no NUL; an accepted table normalizes once and
  then stays the same, with defaults filled. Row text is split by the
  oracle's own reading of `|`, `\|` and `\\` and accepted exactly when its
  cells fit their columns and name `library`, giving one row of exactly
  those cells. The shared oracle is `fuzz/oracles/instance_config.rs`,
  replayed from `bookclerk-control-plane`.
- **`job_cap_request`**: reads the body as an untyped JSON value. It is
  accepted exactly when it is one object with no repeated keys and no keys
  besides `library_id` (a string) and `max_jobs` (`null` or a whole number
  from 0 to 16), both present; the parser then returns the trimmed id and
  that cap, and otherwise refuses it as `Invalid`. The shared oracle is
  `fuzz/oracles/job_cap_request.rs`, replayed from `bookclerk-control-plane`.
- **`branch_request`**: reads the body as an untyped JSON value. It is
  accepted exactly when it is one object with no repeated keys and no keys
  besides `work_id` (a string, required) and `node_id` (absent, `null` or
  a string), where the trimmed `work_id` is 1 to 64 ASCII letters, digits
  and `-`, and a trimmed `node_id` is 1 to 58 lowercase ASCII letters,
  digits, `.`, `_` and `-`. The parser then returns those trimmed ids,
  and otherwise refuses it as `Invalid`. The download request parser reads
  the same bytes: it accepts exactly the bodies the branch request parser
  accepts that have no `node_id` key at all, with the same trimmed work
  id, and refuses the rest as `Invalid`. The shared oracle is
  `fuzz/oracles/branch_request.rs`, replayed from `bookclerk-control-plane`.
- **`take_title_request`**: reads the body as a list of untyped JSON
  members. It is accepted exactly when it is one object whose members are
  `store` and `product_id`, each once and a string, where `store` is 1 to
  64 lowercase ASCII letters, digits, `.`, `_` and `-`, and `product_id` is
  1 to 256 bytes with no control character and no white space at either
  end. The parser then returns both unchanged, and otherwise refuses the
  body as `Invalid`. The shared oracle is
  `fuzz/oracles/take_title_request.rs`, replayed from
  `bookclerk-control-plane`.
- **`title_meta_fill`**: the first byte declares `detailByProductId` and
  `detailByIsbn` for four fake stores; the rest is the query body, read as
  untyped JSON. An object body is served exactly when its known fields
  have the documented types, none is written twice, it names at most 16
  store editions (each a `source` and `product_id` string), and its
  trimmed title, ASIN and ISBN are not all empty. A served query plans at
  most three lookups: at most two by product id, in edition order, at
  listing stores that declared `detailByProductId`, then by ISBN (or an
  ISBN-shaped ASIN) at the stores that declared `detailByIsbn`, never the
  same store and id twice. Positional (array) forms are left to the typed
  parser, and their plan is still checked. The shared oracle is
  `fuzz/oracles/title_meta_fill.rs`, replayed from `bookclerk-discover`.
- **`title_meta_cover`**: reads lines: the found cover URL, the ASIN and
  ISBN of the record it came from (an empty line is none), then one `source<TAB>product`
  line per store edition; the fake store `audible` is installed from a
  path, so its plugin key differs from its id. The products are the
  editions in order, trimmed, with an edition missing either part skipped
  and `audible` mapped to its key. A cover is kept only when its trimmed
  URL starts with `https://`, and then exactly on the products whose
  trimmed id equals the trimmed ASIN or ISBN, ignoring ASCII case; with
  none it is kept nowhere. The shared oracle is
  `fuzz/oracles/title_meta_cover.rs`, replayed from `bookclerk-discover`.
- **`members_books_request`**: reads the body as an untyped JSON value.
  It is accepted exactly when it is one object with no repeated keys and
  exactly the keys `node_id` (a string) and `acquire` (a boolean), where
  the trimmed `node_id` is 1 to 58 lowercase ASCII letters, digits, `.`,
  `_` and `-`. The parser then returns that trimmed id and the boolean,
  and otherwise refuses it as `Invalid`. The shared oracle is
  `fuzz/oracles/members_books_request.rs`, replayed from
  `bookclerk-control-plane`.
- **`upload_manifest`**: the first byte picks the input (`m` for a
  manifest, `o` for an `Upload-Offset` value). A manifest is accepted
  exactly when it is JSON with no repeated keys holding `files` (an object
  with only that key, or the one-element array form serde also reads),
  at most 10,000 files, each an object of `path` (a string), `size` (an
  unsigned integer) and optional `sha256` (`null` or 64 hex digits) and
  nothing else, or the two- or three-element array form, with every path
  admitted by the archive path policy. The specs keep order, sizes and
  lower-cased digests, and no admitted path is absolute, empty, holds a
  `.`, `..` or empty component, a backslash or a NUL. An offset is
  accepted exactly when it is 1 to 19 ASCII digits that fit `i64`. The
  shared oracle is `fuzz/oracles/upload_manifest.rs`, replayed from
  `bookclerk-control-plane`.
- **`member_controls_request`**: the first byte picks the body (`d` for
  the default, `u` for a patron's overrides) and the oracle reads the rest
  as an untyped JSON value. Each body is accepted exactly when it is one
  object with no repeated keys and exactly the key `changes`, an object
  with no repeated keys whose keys are among `link_accounts`, `download`,
  `edit_metadata`, `upload`, `request_books` and `see_prices`. In the
  default's changes each value is a boolean or `null`; in a patron's, the
  string `on`, `off` or `default`, or `null`. A control left out or `null`
  is not changed. The parser then returns exactly those changes, and
  otherwise refuses the body as `Invalid`. The shared oracle is `fuzz/oracles/member_controls_request.rs`,
  replayed from `bookclerk-control-plane`.
- **`patron_sharing_request`**: the oracle reads the input as the list of
  a JSON object's entries, in the order written. The body is accepted
  exactly when it is one object whose keys are among `places`, `reviews`
  and `stats`, each at most once, with a boolean or `null`; `null` and a key
  left out change nothing. The parser then returns exactly that, and otherwise
  refuses the body as `Invalid`. The shared oracle is
  `fuzz/oracles/patron_sharing_request.rs`, replayed from
  `bookclerk-control-plane`.
- **`patron_scope_request`**: the first byte picks the body (`d` for the
  default scope, `u` for a user's) and the oracle reads the rest as an
  untyped JSON value. A scope is accepted exactly when it is one object
  with no repeated keys at any depth and at most the key `rules`, an array
  of at most 16 rules, each exactly `field` (`genre`, `series`, `author` or
  `narrator`), `value` (a string, 1 to 256 bytes once trimmed, no NUL) and
  `effect` (`include` or `exclude`), with no two rules sharing field,
  effect and lowercase trimmed value, and the trimmed rules come to at
  most 1,024 bytes as compact JSON. Both bodies carry `expected_version`,
  32 lowercase hex digits. The default's body is exactly `scope`, such a
  scope, and `expected_version`; a user's body is `expected_version` and
  at most the key `scope`, `null` or such a scope. The parser then returns
  the rules in order with trimmed values and the version, and otherwise
  refuses the body as `Invalid`.
  The shared oracle is `fuzz/oracles/patron_scope_request.rs`, replayed
  from `bookclerk-library`.
- **`chapter_request`**: an input's first byte picks the route (even:
  edit, odd: pin) and the rest is the body, read as an untyped JSON value
  with no key written twice anywhere. An edit is accepted exactly when it
  is one object holding only `chapters`, an array of at most 2,000
  objects each with a string `title`, a whole-number `start_ms`,
  optionally a 32-bit `depth` and no other key, where every title is 1
  to 512 bytes with no control character and no leading or trailing
  white space, every start is at most sixty days of milliseconds and no
  earlier than the one before, and the first depth is 0 and each later
  one at most one deeper than the one before and at most 7; the parser
  then returns exactly those chapters. A pin is accepted exactly when it
  is one object with a `source_kind` naming one of the seven kinds and
  optionally a `source_id`, a string (or `null`, read as empty) of at
  most 256 bytes with no control character. Anything else is refused as
  `Invalid`. The routes refuse a body over the parsers' length limits
  (`413`) and one not sent as JSON (`415`) before parsing it. The shared
  oracle is `fuzz/oracles/chapter_request.rs`, replayed from
  `bookclerk-library`.
- **`work_split_request`**: reads the body as an untyped JSON value. It
  is accepted exactly when it is one object with no repeated keys and
  exactly the key `expression_ids`, an array of strings each 1 to 64 bytes
  long, with 1 to 256 distinct values (a repeated id counts once). The
  parser then returns those ids sorted and distinct, and otherwise refuses
  it as `Invalid`. The shared oracle is `fuzz/oracles/work_split_request.rs`,
  replayed from `bookclerk-library`.
- **`playback_request`**: an input's first byte picks the part. For `s`
  (sync) and `c` (close) the rest is a body, read as an untyped JSON
  value: it is accepted exactly when it is at most 1,024 bytes and one
  object with no repeated keys, a `position_ms`, optionally a
  `listened_ms` and a `duration_ms` (which may be `null`) and no other
  key, each a whole number from 0 to sixty days of milliseconds. The
  parser then returns those numbers unchanged, and otherwise refuses the
  body as `Invalid`. For `t` the rest is a stream path's session id and
  track index, checked byte by byte: accepted exactly when the id is a
  lowercase hyphenated UUID and the index a number from 0 to 511 with no
  sign or leading zero. For `o` (open a session), `p` (set progress),
  `b` (add a bookmark) and `e` (change one) the rest is that route's
  body, at most 4,096 bytes and one object with no repeated or unknown
  keys. A session body has an `edition_id` of 1 to 128 bytes, a `player`
  that is absent, `web` or `desktop`, and an optional `player_name`,
  returned with control characters dropped, trimmed and cut to 64 bytes
  on a character boundary. A progress body's two lengths and its
  `is_finished` flag are each absent, `null` or in range. A bookmark
  body's title, trimmed, is at most 200 bytes with no control character,
  and its `language` is absent, `null` or 2 or 3 lowercase letters.
  For `u` the rest is the body that replaces what is up next: one
  object with the one key `works`, at most 50 different ids of 1 to 128
  bytes, returned in order.
  For `q` the rest is a progress page cursor, decoded with the oracle's
  own Base64 decoder: accepted exactly when it is at most 256 bytes of
  canonical unpadded URL-safe Base64 for a change time, a `|` and an
  edition id of 1 to 128 bytes, and an accepted cursor writes back to
  the same token.
  The routes refuse a body over the parsers' length limits (`413`)
  before reading it as the same JSON type, so they accept nothing the
  parsers refuse.
  The shared oracle is `fuzz/oracles/playback_request.rs`, replayed from
  `bookclerk-library`.
- **`player_request`**: an input's first byte picks the part. A login
  body is accepted only when it is one object with string `username` and
  `password`, and comes back with the username trimmed, both at most 256
  bytes and the password kept out of `Debug`. A card token is accepted
  exactly when, without surrounding whitespace, it is 43 URL-safe Base64
  letters, and comes back without that whitespace. Accepted list and detail
  queries are at most 4,096 bytes, with a page size of at most 1,000 and a
  search term of at most 256 bytes with no control character. An author,
  series or narrator id writes back from its key to the same id, and a
  file `ino` is accepted exactly when it is a canonical decimal below 512,
  and a file's language exactly when it is 2 or 3 lowercase ASCII letters.
  Every length a sync, progress change, batch or bookmark yields is at
  most sixty days of milliseconds, a bookmark title at most 200 bytes, and
  a batch at most 100 entries of entity ids. The browser sign-in's start
  and way back name only the apps the library returns to, the start with
  a 43-byte S256 challenge, and a typed player password normalizes to 20
  symbols of its alphabet that format back to the same password. The
  shared oracle is `fuzz/oracles/player_request.rs`, replayed from
  `bookclerk-player-api`.
- **`access_token`**: the input is read as the token's text, which is never
  accepted, and as a JWT header, a newline and the claims, which the oracle
  signs itself with an RSA key made at start-up. A signed token is accepted
  only when its header names RS256, `exp` has not passed, `token_use` is
  `access` and `sub` is a user id, and it yields exactly that user and
  scope; a plain one that meets those rules is always accepted. The same
  text is refused with another key's signature, none, an HMAC keyed with
  the public key, or changed claims. The shared oracle is
  `fuzz/oracles/access_token.rs`, replayed from `bookclerk-player-api`.
- **`player_socket`**: checks each frame from its leading characters
  rather than through the parser: a frame over 16 KiB is refused as too
  long, `1` alone is a close, `2…` a ping, `3…` a pong, `5` or `6` alone
  nothing, and only `40`, `41` and `42` are a connect, a disconnect and an
  event. An `auth` event carries its first argument when that is a string
  (else an empty token), and any other event's name is at most 64 bytes.
  The shared oracle is `fuzz/oracles/player_socket.rs`, replayed from
  `bookclerk-player-api`.
- **`shelf_request`**: an input is the shelf id, a zero byte, then the
  raw query string. The oracle splits and percent-decodes the query
  itself. A request is accepted exactly when the id is 1 to 200 bytes of
  ASCII lowercase letters, digits, `:`, `_`, `-` or `.`, no parameter of
  `offset`, `limit` and `sort` is given twice, `offset` and `limit` are 1
  to 6 ASCII digits, `offset` is at most 10,000 and `sort` is one of the
  five orders; `limit` is cut to 1 to 96. A refusal names the first rule
  broken. The shared oracle is `fuzz/oracles/shelf_request.rs`, replayed
  from `bookclerk-discover`.
- **`embed_text`**: an input is the title, a zero byte, the genre line,
  a zero byte, then the description. The oracle reads the description as
  the model does (markup and control characters made spaces, the common
  entities decoded, white space collapsed). The text holds one piece per
  part of the description, each led by the title and genre line; there
  are at most 16 parts of at most 1,600 characters, none empty, and they
  follow one another from the start of the description, all of it when
  fewer than 16 were made. A U+001E or U+001F in any field adds no piece
  and no kind, and `KindPlan` asks the model for exactly the pieces, then
  the genre line. The shared oracle is `fuzz/oracles/embed_text.rs`,
  replayed from `bookclerk-discover`.
- **`genre_ladders`**: an input is one genre line. The oracle splits it
  itself: on `;` into ladders and `>` into rungs when it holds either,
  else on commas, keeping each trimmed rung whose lower case is not empty
  and not a label that says only that it is a book or fiction. The line's
  paths (the kept rung above, ` > `, the rung's key) are every kept
  rung's, in order and each once; its narrowest genres are the last kept
  rung of each ladder, each path once, with the kept keys above it; and
  each narrowest path is among the line's paths. The shared oracle is
  `fuzz/oracles/genre_ladders.rs`, replayed from `bookclerk-discover`.
- **`stats_request`**: the first byte picks the part. For `s`, a settings
  body, the oracle reads the bytes key by key: it is accepted exactly when
  it is one object with no repeated keys and at most `time_zone` (a zone's
  name or `null`), `goal` (`null`, or exactly `kind`, `books` or `hours`,
  and `target`, a whole number from 1 to 8,784) and `notice_seen` (a
  boolean or `null`). For `g`, a shared goal, it holds exactly `hours`,
  `null` or a whole number from 1 to 1,000,000. For `p` and `z`, a period
  is one of the four names and a zone one the zone data has, spelled as
  sent. An accepted input yields exactly what it says, and anything else
  is `Invalid`. The shared oracle is `fuzz/oracles/stats_request.rs`,
  replayed from `bookclerk-library`.
- **`taste_request`**: the first byte picks a radar body, a body asking for
  the matches of a list, an axis body, a taste settings body, an axis id
  or a work id. The oracle reads a body
  key by key as untyped JSON values. A radar body is accepted exactly
  when its six fields are each absent, `null` or a string written at most
  once and it names a work, or else a title with at most 16,384 bytes of
  text fields; other keys are not read. A matches body is one `books` list
  of at most 48 such objects, where one a radar would refuse for naming no
  book, or for too much text, is kept as a book with no match. An axis body takes only `name`
  (absent, `null`, or 1 to 60 characters once its white space is cleaned,
  none of them a control character) and `importance` (`less`, `usual` or
  `more`), a settings body only `library_prior` (`on` or `off`), with no
  key written twice. The ids are checked byte by byte: `ax_` and 1 to 40
  ASCII letters, digits or underscores, and 1 to 64 ASCII letters, digits
  or hyphens. A refused body is `Invalid`. The shared oracle is
  `fuzz/oracles/taste_request.rs`, replayed from `bookclerk-library`.
- **`works_filters_request`**: reads the text as an untyped JSON object,
  key by key. It is accepted exactly when every key is a facet, written
  once, naming a list of strings: for a text facet at most 256 bytes once
  the white space around them is dropped (and empty only under `series`),
  for `progress`, `status`, `format` and `match` one of the
  names each has, and at most 40 in all once repeats are dropped, where each `,`,
  `;`, `|` and `>` inside a `genre` value counts as one more (a store's
  label can name several genres). The same text is read as a store
  search's `sort` and `min_match`, split at its first line break: only
  `for_you` orders by the taste, and `min_match` is refused unless it is
  blank, `60` or `80`. Refused text is `Invalid`. The shared oracle is `fuzz/oracles/works_filters_request.rs`,
  replayed from `bookclerk-library`.
- **`preferences_request`**: reads the body as an untyped JSON object,
  entry by entry. It is accepted exactly when it is one object that writes
  none of the keys it reads twice and gives each a value of its type: `null` or a
  string for `default_view`, `discover_sort`, `discover_sort_dir`,
  `theme` and `discover_language` (present at all, a change), `null` or a
  list of strings for `disabled_shelves` and `discover_excluded_sources`,
  `null`, `treemap`, `sunburst` or `bubbles` for `taste_chart`,
  `null`, `shelves`, `covers` or `list` for `library_layout`,
  `null`, `covers`, `list` or `prices` for `store_search_layout`,
  `null`, `spotlight` or `shelves` for `discover_layout`,
  and `null`, `true` or `false` for `show_taste_match`. Other
  keys are ignored, however often written: their values are skipped as
  JSON without being read, so bytes in their strings that are not UTF-8
  refuse nothing, as in the route's JSON reader. A refused body is
  `Invalid`.
  The shared oracle is `fuzz/oracles/preferences_request.rs`, replayed
  from `bookclerk-library`.
- **`follow_request`**: the first byte picks a follow body, a series wish
  body or an id. The oracle reads a body key by key as untyped JSON
  values. A follow body takes only `notify` (`null` or a boolean, on
  unless false) and `wish_track`, a series wish body (which may also be
  empty or `null`) only `track`, with no key written twice. A track is `null`, or a
  string whose trimmed text is blank (no track) or 1 to 64 bytes of ASCII
  letters, digits, `:`, `-`, `_` and `*`. The id is checked byte by byte:
  1 to 128 ASCII letters, digits, hyphens or underscores. A refused body
  is `Invalid`. The shared oracle is `fuzz/oracles/follow_request.rs`,
  replayed from `bookclerk-library`.
- **`personal_request`**: the first byte picks a review object, a
  work-state edit carrying only `review`, a work-state edit carrying only
  its rating fields, one carrying only its reading fields, or a
  personal-sync or scan body. The
  oracle reads each key by key as untyped JSON values, keeping repeated
  keys, and refuses any key written twice. A review takes a `text` string
  whose trimmed text is 1 to 8192 bytes with no control character but
  line breaks and tabs, and otherwise only `title` (`null` or a string of
  at most 256 bytes once trimmed with no control character, none when
  blank) and `post_to_store` (a boolean, off when absent). Those are the
  characters the plugin ABI refuses in a review a store reads back, so an
  accepted review survives the round trip. In a work-state edit
  a missing `review` keeps the stored one, `null` removes it, and an
  object is checked as a review. A rating edit takes only
  `rating_overall`, `rating_performance` and `rating_story`, each `null`
  (cleared) or a number equal to one of the ten half stars from 0.5 to 5,
  compared against a listed table rather than computed. A reading edit (after a byte that picks
  the work's stored shelf) takes only `is_finished` (`null` or a boolean),
  `reading_status` (`null` or `want_to_read`, `reading`, `read` or
  `did_not_finish`), and `started_on` and `finished_on` (`null` or a
  calendar day written `YYYY-MM-DD`, years 1000 to 9999, checked with
  chrono). The oracle settles the finished flag and the shelf by its own
  table: finishing alone shelves the work as read, unfinishing alone takes
  it off read only, read alone marks it finished, and any other shelf or
  none alone marks it unfinished. A personal-sync, scan or permission body is exactly
  `{"enabled": <boolean>}`. A refused body is `Invalid`. The
  shared oracle is `fuzz/oracles/personal_request.rs`, replayed from
  `bookclerk-library`.
- **`fingerprint_segment`**: decoding never panics and returns at most
  2,048 hashes. An accepted segment is canonical: the Chromaprint
  library's compressor, which this project did not write, turns its
  hashes back into the same bytes. Read as raw hashes, the input
  compresses to at most 25,348 bytes and decodes to the same hashes; an
  input too short for one hash compresses to an empty segment, which the
  decoder refuses. The oracle is `fuzz/oracles/fingerprint_segment.rs`, replayed from
  `bookclerk-fingerprint`.
- **`transcript_file`**: reading never panics, and a file that does not
  end in a line feed or is over 64 MiB is refused. An accepted file is
  read again as untyped JSON lines and keeps every rule of the layout:
  the header names layout 1, a model, a revision, at most 1,000 hours of
  audio and spans listened to that are in order, apart and inside the
  audio; each stretch starts no earlier than the last one ended, lies
  inside one span and holds one line of text; words appear only when the
  header says so, in order, inside their stretch and without white space.
  It writes back to bytes that read to the same transcript. The windows
  it is embedded in are in order, apart and inside what was listened to,
  their pieces are never empty nor over 1,600 characters (the limit the
  oracle asks for), and together
  they hold all of the text in order. The captions it is shown as are in
  order, never overlap and are never of no length, each of one or two
  lines, every word in exactly one of them, and the WebVTT file holds a
  timing line and the text for each with no markup in it. The ebook it
  is written as, with and without chapters, has every word in exactly
  one paragraph and in order, no empty paragraph, no control character,
  and no markup or entity that the text brought. The oracle is
  `fuzz/oracles/transcript_file.rs`, replayed from `bookclerk-transcript`.
- **`public_url`**: the input is an address. An accepted one starts with
  `https://`, has a host that nothing signs in to, holds no control
  character and no backslash, and is at most 2,048 bytes; a plainly written
  one is accepted. The rules are read from the text, without the URL parser
  the crate uses. The shared oracle is `fuzz/oracles/public_url.rs`,
  replayed from `bookclerk-library`.
- **`transcript_words`**: reading never panics, and a refused segment
  leaves no word behind. An accepted one holds words of 1 to 160 bytes,
  each once, in byte order and said at least once; written again they
  read back the same and are no longer than the input, unless that is so
  near the size limit that they take a second segment, whose first word
  is then spelled in full. The input read as ASCII text gives the counts
  a plain split at everything but letters, digits, apostrophes and
  hyphens gives, once initials and grouped digits are put together and
  only the first 131,072 different words are kept. The oracle is
  `fuzz/oracles/transcript_words.rs`, replayed from
  `bookclerk-transcript`.
- **`biography_request`**: reads the body as an untyped JSON value. It is
  accepted exactly when it is one object with the key `text` written once
  and no other, a string of 1 to 32,768 bytes once trimmed, its CRLF line
  ends read as LF, with no control characters but tab and line breaks. An
  accepted body yields that text. The oracle is
  `fuzz/oracles/biography_request.rs`, replayed from `bookclerk-library`.
- **`work_tags_request`**: reads the body as an untyped JSON value. It is
  accepted exactly when it is one object with no repeated keys and exactly
  the key `tags`, an array of strings each at most 256 bytes once trimmed,
  with at most 32 distinct non-blank values ignoring case. The parser then
  returns those values trimmed, in the order sent with the first spelling
  kept, and otherwise refuses it as `Invalid`. The shared oracle is
  `fuzz/oracles/work_tags_request.rs`, replayed from `bookclerk-library`.
- **`collections_request`**: reads the body as an untyped JSON value. It
  is accepted exactly when it is one object with no repeated keys at any
  level and exactly the key `collections`, an array of at most 32 objects
  with exactly `name` and `prefixes`. Each name, trimmed, is 1 to 64 bytes
  with no NUL and no two match ignoring case; each collection has 1 to 8
  prefixes, each trimmed, non-empty, not starting with `/`, with no NUL,
  and at most 256 bytes once a closing `/` is added; and the result comes
  to at most 8 KiB as compact JSON. The parser then returns the trimmed
  names and normalized prefixes (repeats dropped) in the order sent, and
  otherwise refuses it as `Invalid`. The shared oracle is
  `fuzz/oracles/collections_request.rs`, replayed from `bookclerk-library`.
- **`sharing_request`**: reads the body as an untyped JSON value. It is
  accepted exactly when it is one object with no repeated keys and no keys
  besides `library_id`, `share_books`, `include_branches`,
  `list_members_books`, `work_for_members`, `keep_member_copies` and
  `keep_copies`, with a string `library_id` and booleans for `share_books`
  and `include_branches`, and each of the other four absent, `null` or a
  boolean. The parser then returns the trimmed id and those values, with
  an absent or `null` setting left unset (kept as stored) rather than read
  as `false`, and otherwise refuses it as `Invalid`. The shared oracle is
  `fuzz/oracles/sharing_request.rs`, replayed from `bookclerk-control-plane`.
- **`connections_request`**: feeds each input to both parsers and reads it
  as an untyped JSON value. An add body is accepted exactly when it is one
  object with no repeated keys anywhere and only `library_id` (a string)
  and `accounts`, an array of 1 to 64 objects that each hold exactly a
  string `plugin_key` and a string `account_id`; the parser then returns
  the trimmed id and the accounts as sent. A disconnect body is accepted
  exactly when it is one object with no repeated keys, string
  `plugin_key` and `account_id`, and `everywhere` absent (read as `false`)
  or a boolean, and nothing else. Anything else is refused as `Invalid`.
  The shared oracle is `fuzz/oracles/connections_request.rs`, replayed
  from `bookclerk-control-plane`.
- **`oidc_refresh_token`**: reads the token as sent. It is accepted exactly
  when it is 65 bytes, a dot at offset 32 and lowercase hex everywhere else.
  It is then kept byte for byte, its stored hashes are those of its first 32
  bytes and of the whole, and the token that replaces it names the same
  grant and reads back. Whether the grant exists, and whether the token is
  its current one, is checked after, by the route's tests. The oracle is
  `fuzz/oracles/oidc_refresh_token.rs`, replayed from `bookclerk-library`.
- **`provider_sign_in`**: reads one byte, a third of the seconds since the
  request started, and the claims as JSON. They show a fresh sign-in exactly
  when they are an object whose `auth_time` is written as a whole number of
  seconds from a minute before the start to a minute after now. The token's
  signature is checked before, by the route. The oracle is
  `fuzz/oracles/provider_sign_in.rs`, replayed from `bookclerk-library`.
- **`passkey_claim`**: reads one length byte (zero for no handle), the user
  handle and the credential id. A claim is read exactly when the handle is
  sixteen bytes, `bookcler` in ASCII and a big-endian id from 1 to the
  largest signed 64-bit number, and the credential id is 1 to 1023 bytes. Its
  handle is then the one the library gives that user, and its stored spelling
  decodes, by the oracle's own base64url reader, to the bytes sent. Whether
  the passkey is that user's and its signature verifies is checked after, by
  the route's tests. The oracle is `fuzz/oracles/passkey_claim.rs`, replayed
  from `bookclerk-library`.
- **`queue_entry_request`**: reads the value as a JSON tree that keeps
  repeated keys. It is accepted exactly when it is one object of a `work_id`
  (not blank, at most 256 bytes, no control character) and an optional
  `recording` with a known `kind`, a boolean `abridged` and an optional
  `language`, with no repeated or other key. In a fixed queue an accepted
  value finds only the entry of exactly that work and recording, or, when it
  names no recording, the work's one tracked entry; a work id that spells
  another entry's key finds only its own. The oracle is
  `fuzz/oracles/queue_entry_request.rs`, replayed from `bookclerk-library`.
- **`pace_request`**: reads the body as an untyped JSON value. It is
  accepted exactly when it is one object with no repeated keys and no keys
  besides `mode`, `downloads_per_day`, `min_gap_seconds` and
  `clear_cooldown`; `mode` is `default`, `custom` or `unlimited`;
  `clear_cooldown` is absent, `null` or a boolean; and each number is
  absent, `null` or a whole number in range (1 to 10000 downloads, 0 to
  86400 seconds). Only `custom` may carry a number, and it needs at least
  one. Anything else is refused as `Invalid`. The shared oracle is
  `fuzz/oracles/pace_request.rs`, replayed from `bookclerk-library`.
- **`account_mail_request`**: the first byte picks the body (even:
  settings, odd: verify) and the rest is read as an untyped JSON value. It
  is accepted exactly when it is one object with no repeated keys whose
  only key is `plugin_instance_id` (`null`, or 1 to 128 printable ASCII
  bytes with no space) or `token` (exactly 64 lowercase hex characters),
  and the parsed value equals the one written. Anything else is refused as
  `Invalid`. The routes read the same `AccountMailSettingsRequest` and
  `VerifyEmailRequest` types with axum's JSON extractor and call the same
  `validate`, so the target covers their reading and validation. The
  shared oracle is `fuzz/oracles/account_mail_request.rs`, replayed from
  `bookclerk-library`.
- **`connected_services_request`**: the first byte picks the body (`t` for
  a link address's token, `r` for a removal, `c` for a link code), checked against the body read
  as an untyped JSON value. Each must be one object with no key written
  twice and no keys but its own. A token body has only `token`, exactly 43
  base64url characters, kept as sent and never shown by its `Debug` text. A
  removal has `plugin_key`, a string, and `external_id`, 1 to 256 bytes
  without control characters. A code body has only `plugin_key`. That a used, replaced or expired token links
  nothing is checked by the store tests under every database profile. The
  shared oracle is `fuzz/oracles/connected_services_request.rs`, replayed
  from `bookclerk-library`.
- **`password_reset_request`**: the first byte picks the body (modulo 6:
  ask, link, finish, recovery, cancel, policy) and the rest is read as an untyped
  JSON value. Each
  body must be one object with no repeated keys and no keys but its own.
  An accepted ask address equals the `email` string trimmed and
  lowercased, is at most 254 bytes and has a dotted domain, and a plain
  address is never refused. A link is `token`, exactly 64 lowercase hex
  characters. A finish body carries `token` and `password` (at least 8
  characters and at most 1024 bytes, not all spaces, kept as sent), and at
  most one of `totp_code` (six digits) and
  `passkey` (exactly `challenge_id`, 1 to 64 printable ASCII bytes, and
  `credential`, an object WebAuthn's own type reads, with no key written
  twice at any depth), `null` counting as absent; the parsed values equal
  the ones written. A recovery body is exactly `token` and `password`,
  read as in a finish body, and a cancel body is one `token`, as for a
  link. A policy body is exactly `member_delay_days` and
  `administrator_delay_days`, each a whole number of days from 0 to 90,
  and the parsed waits equal the ones written. Anything else is refused
  as `Invalid`. The shared
  oracle is `fuzz/oracles/password_reset_request.rs`, replayed from
  `bookclerk-library`.
- **`download_resume`**: the input is a flags byte (the length is already
  known; the answer sent `Content-Length`; it sent `Content-Range`), the
  resume offset, the known length and the `Content-Length` (eight bytes
  each, big endian), the status (two bytes) and then the `Content-Range`
  value as sent. The parser answers exactly what the oracle reads by
  splitting the value as UTF-8 text and folding digits into a 128-bit
  integer; and the step equals the one the oracle works out from the
  rules: a `206` is appended only when its range starts at a non-zero
  offset, its length agrees with a known one and its `Content-Length`
  with its span, and the step names the range's end so the body is held
  to it; a `200` replaces the partial; a `416` finishes it only at
  `bytes */<offset>`; `408`, `429` and `5xx` retry; any other status fails.
  Seeds named after a step (`append-*`, `replace-*`, `complete-*`,
  `startover-*`, `retry-*`, `fail-*`) must take it. The shared oracle is
  `fuzz/oracles/download_resume.rs`, replayed from `bookclerk-plugin-sdk`.
- **`offer_terms`**: the input is one offer, a field per line, converted
  both as a catalog hit and as a purchase hint. Prices are the ones stated,
  or zero for a `FREE` label alone. A regular price and a sale end are kept
  exactly when the regular price is above the public one, and the end reads
  as the date and time stated. Credits are 1 to 1,000 and never beside a
  refusal. The converted offer goes back over the wire unchanged. The shared
  oracle is `fuzz/oracles/offer_terms.rs`, replayed from
  `bookclerk-storefront`.
- **`throttle_reason`**: restates the throttle words byte by byte. Refusal
  text is a throttle exactly when it contains `throttl`, `rate limit`,
  `rate-limit`, `ratelimit`, `too many requests` or `429`, ignoring ASCII
  case;
  changing the text's case never changes the answer, adding "Too Many
  Requests" always makes it a throttle, and adding other limit wording
  (a device or download limit, "Too many devices registered") never
  makes a plain refusal one. The
  shared oracle is `fuzz/oracles/throttle_reason.rs`, replayed from
  `bookclerk-storefront`.
- **`tray_menu`**: the first byte counts the ids that follow, and the rest
  is property or event names by line. Each input is asked of the daemon's
  menu and of one with check marks, as the desktop app's has, before and
  after a mark changes. A table of each menu, written out in the oracle,
  says what every request gets: a layout only for the root and the five
  entries, children only below the root, exactly the properties asked for,
  each known id once however often it was asked for, and an action only for
  the event `clicked` on a line that does something. Unknown ids are refused
  or reported, never acted on. The shared oracle is
  `fuzz/oracles/tray_menu.rs`, replayed from `bookclerk-tray`.
- **`media_controls`**: the first byte says whether something is loaded,
  whether its length is known and whether the request names the loaded
  track; the length and the request's signed microseconds follow. A seek
  keeps its size and sign over the whole range. A position reaches the
  player, unchanged, exactly when something is loaded, the track is the
  loaded one and the position is neither negative nor past a known end.
  The shared oracle is `fuzz/oracles/media_controls.rs`, replayed from
  `bookclerk-window-policy`.
- **`window_policy`**: restates the policy from the bytes. A request is
  refused as foreign exactly when its `Origin` is not byte for byte one of
  the two app origins, or when it has no `Origin`, is a write, and its
  `Referer` is not a URL on an app origin or, without a `Referer`, it lacks
  the app's own header; otherwise it is refused exactly when its path is the
  node API or the live socket, or when the window shows another site's page
  and it is anything but a read outside `/api` and `/oidc`, by whole
  segments. The
  headers the router sees never hold the page's cookies, credentials,
  `Referer` or forwarding headers, always hold one `Host: localhost` and
  one `Origin: http://localhost`, carry `Bearer <token>` only when a token
  was given and the window's own `Cookie` text only when cookies were
  given, and keep every other header unchanged. Navigation allows app
  pages always and, only while a join is open, `https` and loopback `http`
  sign-in pages, with the return to the join callback kept on its path. The
  `live` command answers only the webview labelled `main` on an app page.
  The system browser is handed only `https` and loopback `http` addresses
  of visible ASCII, with no user name, password or backslash. The shared oracle is `fuzz/oracles/window_policy.rs`, replayed from
  `bookclerk-window-policy`.

## Boundaries outside the Rust workspace

These boundaries follow the ADR's rule for non-Rust tooling (decision 6).
Each one has a replay test and seeded mutation fuzzing, checked against
an independent oracle, and most replay a seed corpus. Python scripts run
them on every pull request; the Workers run them in `npm test`, inside the
Workers runtime (Vitest with `@cloudflare/vitest-plugin`), which reads each
corpus through Vite rather than from disk. The collector's summary and
Triage now fuzz tests run in Node instead, since their oracles are Python
subprocesses.

### Diagnostics scripts (Python)

The tests live in `scripts/tests/`, and each corpus beside them.

- **Holding issue editor**
  (`tools/diagnostics-collector/scripts/holding_issue.py`). It appends
  report IDs to the hidden report block in the body of the GitHub issue
  that holds untriaged reports, a body anyone with triage rights can edit.
  - Test and corpus: `test_holding_issue.py`, `holding_issue_corpus/`.
  - Oracle: an independent reading of the body, using the dashboard's
    block rule. Only a body whose last block's ID lines end on its `-->`
    line is edited. The new IDs follow the listed ones inside it, nothing
    else in the body changes, the list and body stay within their caps, and
    a second append changes nothing.
- **Triage plan validator**
  (`tools/diagnostics-collector/scripts/validate_plan.py`). It decides what
  model output reaches public issues.
  - Test and corpus: `test_diagnostics_plan.py`,
    `diagnostics_plan_corpus/`.
  - Oracle: no links, mentions, cross-references, raw HTML, comments, or
    forged Report IDs or report blocks. Only batch report IDs, listed bare
    in the one report block that ends the body, and at most five issues.
    Attachments go only to the issues the collector offered, with only
    batch report UUIDs, each report under one issue and in no new issue,
    and at most twenty issues.
- **Regression issue planner**
  (`tools/diagnostics-collector/scripts/regression_issue.py`). It turns the
  `regression_of` entries of an ingest pull into public issues. Their
  versions and platforms come from reports anyone can submit, and their
  titles from issues anyone with triage rights can edit.
  - Test and corpus: `test_regression_issue.py`,
    `regression_issue_corpus/`.
  - Oracle: an independent re-derivation of the groups. One issue per
    closed issue and `major.minor` line, at most ten. Only the pull's
    report IDs, listed bare in the one report block that ends the body. A
    marker line names the validated issue number. No links, mentions, raw
    HTML or references in the title and prose beyond the closed issue and
    its fix pull request, both validated integers.
  - The dashboard's Report IDs parser (`dashboard/report-ids.ts`, below)
    reads that marker.
- **Summary comment renderer**
  (`tools/diagnostics-collector/scripts/summary_comment.py`). It turns the
  collector's `GET /issues/summaries` answer (counts, plus versions and
  platforms taken from reports anyone can submit) into the one comment the
  ingest run keeps on each issue.
  - Test and corpus: `test_summary_comment.py`, `summary_comment_corpus/`.
  - Oracle: an independent re-derivation. The first valid entry per issue,
    at most twenty, with the marker first. Only the answer's report IDs,
    each linked only to its own dashboard page. No links, mentions, raw HTML
    or references outside code spans, and no Report IDs heading.
  - The dashboard's port of the renderer
    (`tools/diagnostics-collector/dashboard/summary.ts`, behind the owner's
    "Update GitHub now" button) is held to the Python module as its oracle.
    `tools/diagnostics-collector/summary.fuzz.test.ts` renders the same seed
    corpus, and seeded text and value mutations of it, on both sides (the
    Python side through `scripts/tests/summary_comment_oracle.py`). It
    requires identical comments, fingerprints and origin checks.
- **Ingest release-tag reader**
  (`tools/diagnostics-collector/scripts/release_baseline.py`). It turns the
  GitHub `releases/latest` response into the tag the ingest job writes to
  `$GITHUB_OUTPUT` and passes to `/report`.
  - Test and corpus: `test_release_baseline.py`,
    `release_baseline_corpus/`.
  - Oracle: a refusal, an empty tag for a draft or prerelease, or exactly
    the body's own `tag_name` when it is 1–64 characters of
    `[A-Za-z0-9._-]`.

### Plugin SDK manifest readers (TypeScript and Python)

Both SDKs' author tools (`check`, `fmt`, `package`, `types`, `smoke`) read
`plugin.toml` through an exact reader that lexes the text itself before the
TOML parser sees it, to keep 64-bit integers and nanosecond date-times as
the host does. It refuses what the host's parse refuses: a float in a field
the host reads as an integer (a fixed list; free-form values and keys the
host ignores keep their floats), an integer outside that field's Rust type
(`u16`, `u32` or `i64`), an integer outside the range a free-form
value holds (signed 64-bit in `[vars]`, up to unsigned 64-bit in an event
`filter` or a setting `default`), and an impossible calendar date, which
`smol-toml` would roll forward.

- Readers: `packages/plugin-sdk/src/tools/toml-exact.ts` and
  `packages/plugin-sdk-python/src/bookclerk_plugin_sdk/_toml_exact.py`.
- Tests and corpus: the fuzz block of
  `packages/plugin-sdk/scripts/test-tools.mjs`,
  `packages/plugin-sdk-python/tests/test_toml_exact_fuzz.py`, and the shared
  `crates/bookclerk-plugin-abi/fixtures/tools/toml-exact-corpus/`. Each
  replays the corpus, then reads seeded mutations of it and of generated
  documents.
- Oracle: the language's plain TOML parser (`smol-toml`, `tomllib`) on the
  same text. A document it refuses is refused. A document it accepts reads
  to the same shape and values, and each date-time's canonical text parses
  back to the oracle's value. The only other outcomes allowed are the float
  refusal when the oracle's parse holds a float, a typed field's range
  refusal, the free-form range refusal when the oracle's parse holds an
  integer outside the signed 64-bit range, and (TypeScript) the
  date refusal when JavaScript `Date` rolls the refused date forward.

### Plugin SDK theme checks (TypeScript and Python)

Both SDKs' author tools check a theme package's `theme.json` and logos
themselves, with the host's rules and messages. The host checks the package
again with `bookclerk-theme`, which `theme_package` fuzzes.

- Readers: `packages/plugin-sdk/src/tools/theme.ts` and
  `packages/plugin-sdk-python/src/bookclerk_plugin_sdk/_theme.py`.
- Tests and corpus: `packages/plugin-sdk/scripts/fuzz-theme.mjs` (part of
  `test:tools`) and `packages/plugin-sdk-python/tests/test_theme_fuzz.py`.
  Each replays the shared `theme-cases.json` and `fuzz/corpus/theme_package/`,
  then checks seeded mutations of them, generated documents, and logos put
  together from random chunks.
- Oracle: the published JSON schema, `crates/bookclerk-theme/schema/theme.json`,
  with a small grammar for fonts, descriptions and paths. A document is
  accepted only when it fits, and refused for its shape only when it does
  not. Accepted text has WCAG AA contrast by the test's own formula, and a
  contrast refusal names the number the formula finds. A logo gives the
  answer its parts call for, and an accepted logo with any byte changed,
  added or cut is refused.

### Docs publishing (Python)

- **Previous dates reader** (`previous_dates` in
  `scripts/docs-publish.py`). It reads the docs repository's current
  `last-updated.json`, which carries the generated pages' dates forward
  from one publish to the next.
  - Test and corpus: `scripts/tests/test_docs_publish.py`,
    `scripts/tests/docs_publish_dates_corpus/`.
  - Oracle: an independent reading of the document's shape by exact types,
    of each date digit by digit against a days-in-month table, and of an
    optional `THH:MM:SSZ` time field by field.

### Image publishing (Python)

- **Release-tag reader** (`scripts/image_release_tags.py`). It turns a
  published release's `tag_name` into the registry tags
  `images-publish.yml` pushes.
  - Test and corpus: `scripts/tests/test_image_release_tags.py`,
    `scripts/tests/image_release_tags_corpus/`.
  - Oracle: a refusal, or exactly `<major>.<minor>.<patch>`,
    `<major>.<minor>`, `<major>` and `latest` when the tag is `v` and
    three dot-separated ASCII numbers of one to nine digits without
    leading zeros.

### EDItEUR files (Python)

- **Thema page reader** (`newest_links` in `scripts/editeur_files.py`).
  `editeur-files.yml` reads EDItEUR's Thema page each month to find the newest
  Thema scheme and BISAC mapping, then downloads both to compare them with the
  bundled copies.
  - Test and corpus: `scripts/tests/test_editeur_files.py`,
    `scripts/tests/editeur_files_corpus/`.
  - Oracle: a refusal, or the newest file of each kind among links whose
    paths are taken apart by hand. Every address is `https` on EDItEUR's own
    host, and every name is plain letters, digits, dots, spaces and
    underscores.

### Desktop installers (Python)

- **Desktop installer eligibility** (`trusted_runs` and `has_package` in
  `scripts/desktop_packages.py`). Scheduled runs and manual runs on `main` use GitHub run and
  artifact records to select missing installers. Release events build all three
  platforms.
  - Test and corpus: `scripts/tests/test_dev_env.py`,
    `scripts/tests/desktop_packages_corpus/`.
  - Oracle: an installer can be reused when its exact archive name, positive
    size, lowercase SHA-256 digest, unexpired state and producing run ID match.
    A qualifying run was scheduled or manually started on the same repository,
    revision and main branch. Pages are limited to 100 records and 4 MiB.

### Demo deploy (Python)

- **Registry and health readers** (`manifest_digest` and `live_version` in
  `scripts/demo_image.py`). `demo-deploy.yml` reads the registry's
  manifest for the published demo image and the live demo's
  `/_demo/health` answer. The digest becomes the image the public demo
  runs (after its attestation is verified), and the live commit decides
  whether a deploy happens at all.
  - Test and corpus: `scripts/tests/test_demo_image.py`,
    `scripts/tests/demo_image_corpus/` (manifests under `digest/`, health
    answers under `live/`).
  - Oracle: a digest only when the answer is a JSON object whose `digest`
    is a string of `sha256:` and 64 lowercase hex digits; a live commit
    only when `configured` is exactly `true` and `version` is 40 lowercase
    hex digits, each checked character by character.

### Model packs (Python)

- **Registry reply readers** (`parse_token_reply`, `upload_target` and
  `blob_redirect` in `scripts/model_packs.py`). `model-packs.yml`
  publishes each pack with the registry's HTTP API, and fetches a source
  file that is a registry blob the same way. The registry's token reply
  becomes a request header, its `Location` answer to an upload is where
  the token and the blob are sent next, and its `Location` answer to a
  blob request is the address opened next, without the token.
  - Test and corpus: `scripts/tests/test_model_packs.py`,
    `scripts/tests/model_packs_corpus/` (token replies under `token/`,
    upload `Location` values under `location/`, blob redirects under
    `redirect/`).
  - Oracle: a token only when the reply is a JSON object whose `token` is
    1 to 8,192 characters, each checked against the bearer-token
    alphabet; an upload address only when the location is a path, or an
    https address on the registry's own host, of URL characters checked
    one by one, never starting with `//`; a blob address only when the
    location is https, its host is 1 to 253 lowercase letters, digits,
    dots and hyphens starting with a letter or digit, with an optional
    port of 1 to 5 digits, and its path is at most 4,096 URL characters
    checked one by one.

The upstream model files the builder reads are not a boundary of this
kind: each is refused unless its size and SHA-256 match the pin in
`scripts/model-packs/models.json` before anything parses it. That holds
for a copy restored from the workflow's cache as for a download.

### Embedding model training (Python)

A maintainer runs `tools/embedding-training` by hand; no workflow does.

- **Chat reply reader** (`read_reply` in
  `tools/embedding-training/embedding_training/phrases.py`). A chat server
  that the maintainer names writes search phrases, which the model is then
  trained on.
  - Test and corpus: `scripts/tests/test_embedding_training.py`,
    `scripts/tests/embedding_training_corpus/chat/`.
  - Oracle: the text at `choices`, first entry, `message`, `content`,
    reached one step at a time by exact JSON types; anything else is
    refused.
- **Wikipedia reply reader** (`introductions` in
  `tools/embedding-training/embedding_training/wikipedia.py`). The API's
  answers give a test its introductions. They are measured on and never
  trained on.
  - Test and corpus: `scripts/tests/test_embedding_training.py`,
    `scripts/tests/embedding_training_corpus/wikipedia/`.
  - Oracle: a reader that gathers every `extract` in the reply; each
    introduction must be the start of one of them, under a title that was
    asked. Replies built from known renames and texts must give those texts
    back.
- **Sentence and debate readers** (`sentence` and `paragraphs` in
  `tools/embedding-training/embedding_training/general.py`). Downloaded
  archives of Tatoeba and Europarl give general text that the model is kept
  steady on. The archives themselves are read by Python's `tarfile`, and
  nothing is unpacked to disk.
  - Test and corpus: `scripts/tests/test_embedding_training.py`,
    `scripts/tests/embedding_training_corpus/tatoeba/` and `europarl/`.
  - Oracle: a line cut at its tabs one at a time, and a scan of the
    markup one character at a time. Both must give exactly the same texts.

The model files and catalog records the scripts read are not a boundary of
this kind: models are pinned to a commit and none of their code is run, and
the records come from Bookclerk's own importer.

### Workerd pin bump (Python)

- **Pyodide bundle reader** (`scripts/pyodide_bundle.py`).
  `workerd-pin-bump.yml` reads `build/python_metadata.bzl` from the workerd
  source tree at the new release's tag. The chosen file name becomes a
  download address, and its digest what the download is checked against.
  - Test and corpus: `scripts/tests/test_pyodide_bundle.py`,
    `scripts/tests/pyodide_bundle_corpus/`.
  - Oracle: generated lists whose answer is known by construction, with the
    digest encoded six bits at a time. A mutated list is refused, or its
    backport and encoded digest are found in the list by plain text search.

### Tool versions bump (Python)

- **Releases listing and digest readers** (`select_release` and
  `parse_digest` in `scripts/tool_versions.py`). `tool-versions-bump.yml`
  reads a tool's GitHub releases listing and its image digest from the
  registry. The chosen version is written to `.tool-versions`, the
  Dockerfiles and the pull request title; the digest to the Dockerfiles'
  `FROM` lines.
  - Test and corpus: `scripts/tests/test_tool_versions.py`,
    `scripts/tests/tool_versions_corpus/` (listings named `<tool>__<case>`;
    digests under `digest/`).
  - Oracle: an independent reading of the listing by exact JSON types,
    each version digit by digit, and each `published_at` against a
    days-in-month table; the pick must be the newest non-draft,
    non-prerelease release past the cooldown and above the pin. A digest
    is accepted only as `sha256:` and 64 lowercase hex digits, checked
    character by character.
- **install-action manifest reader** (`parse_install_manifest` in
  `scripts/tool_versions.py`). For a tool CI installs with
  `taiki-e/install-action` (cargo-nextest), `tool-versions-bump.yml` reads
  that action's `manifests/<tool>.json` at the commit the workflows pin, and
  the pick must be a version the manifest lists for every CI platform.
  - Test and corpus: `scripts/tests/test_tool_versions.py`,
    `scripts/tests/tool_versions_corpus/install_manifest/`.
  - Oracle: an independent reading of the manifest that keeps only exact
    `X.Y.Z` keys whose entry is an object with, for Linux x86-64, Windows
    x86-64 and one macOS target, an object whose `hash` is 64 lowercase hex
    digits, checked character by character; any malformed exact-version or
    platform entry refuses the whole manifest.

### Visual baselines (Python)

- **Lock, screenshot set, comparison report, change list, recheck
  targets, Playwright pin, approval and role readers** (`parse_lock`, `png_size`,
  `validate_set`, `compare_finished`, `parse_changes`, `parse_targets`,
  `playwright_pin`, `parse_approval`, `parse_command`, `parse_membership` and `parse_role` in
  `scripts/visual_baselines.py`).
  The `ui-visual` CI job fetches the commits a pull request's
  `ui/visual/baselines.lock` names, and the `Visual baselines` workflow
  commits the screenshots a pull request's run recorded, reads that run's
  comparison report, reads the pull requests a visual recheck run lists,
  reads the `.tool-versions` of a pull request the recheck may pick,
  and acts on edits of its review comment.
  - Test and corpus: `scripts/tests/test_visual_baselines.py`,
    `scripts/tests/visual_baselines_corpus/` (named `<kind>__<case>`).
  - Oracle: an independent byte-by-byte reading of the lock (sorted
    `<path> <40 lowercase hex digits>` lines after optional comments), of
    each `Change:` line, of the report's `errors` and counts by exact JSON
    types, of the recheck targets by exact keys and JSON types with
    commit ids checked character by character, of the one `playwright`
    line's three dotted numbers byte by byte, of the PNG signature and `IHDR` header with
    hand-decoded big-endian sizes, of each path piece by piece, and of
    each event by exact JSON types, accepting an edit only when ticking the
    one checkbox turns the old body into the new one (CRLF line endings
    read as LF on both sides), and a reply only when
    it is exactly `@bookclerk approve-visuals` in ASCII, case and
    surrounding whitespace aside (look-alike letters are refused), with
    nothing or one space and 12 lowercase hex digits after it. A recheck
    artifact counts as a job's own only when exactly one artifact has the
    name, its id and times have the right JSON types, and it was created
    while that job's successful upload step ran, give or take three
    seconds.

### Client constants (Python)

- **Constant checker** (`check_constant` in
  `scripts/librofm-apk-probe/constants.py`). The API probes read suggested
  constants out of a store's Android app, and the job that writes them into
  a client holds the automation App's key (see
  [Where the App key may be used](automation.md#where-the-app-key-may-be-used)).
  It accepts a value only when it can end neither a string literal nor a
  comment, and never one that moves the client to another site.
  - Test and seeds: `ConstantTests` in
    `scripts/tests/test_librofm_apk_probe.py` (the seeds are short text
    pairs, so they are listed in the test), with 20,000 mutations of them.
  - Oracle: an accepted value reads back as itself from a JSON string
    literal, holds no `*` or backtick, and, for a URL, keeps a host under
    the store's own domain.

### Fuzz-crash findings (Python)

- **Findings reader** (`parse_findings` in `scripts/fuzz-crash-triage.py`).
  The job that files draft advisories holds the automation App's key and
  reads what the job that ran the fuzzers wrote. It accepts only the exact
  fields with their JSON types, a 64-digit lowercase hex signature, a plain
  target name, and a reproducer named after that signature, so a finding
  can't name another file to attach.
  - Test and corpus: `ParseFindingsTests` in
    `scripts/tests/test_fuzz_crash_triage.py`,
    `scripts/tests/fuzz_findings_corpus/` (files named `ok__<case>` or
    `bad__<case>`), with 20,000 mutations of them.
  - Oracle: a second reading of the format, with the field types written
    out by hand and the signature and target checked character by
    character, accepts the same files and reads the same findings.

### Fuzz target chooser (Python)

- **Affected targets** (`affected` in `scripts/fuzz_affected.py`).
  `cflite-pr.yml` reads the pull request's changed file names, manifests and
  lockfile, which its author chose, and decides which targets to build (see
  [Build time](#build-time)). A wrong answer can only leave a target to the
  daily batch run, and an unreadable file fails the job.
  - Test and corpus: `scripts/tests/test_fuzz_affected.py`, over the
    repository's own manifest, lockfile and targets.
  - Oracle: for a change to each crate and random sets of changed files, no
    target is left out that links a changed crate according to the crates'
    own manifests, which the chooser doesn't read (it follows the lockfile).

### CodeQL language chooser (Python)

- **Changed-path reader** (`parse_paths` and `rust_reason` in
  `scripts/codeql_languages.py`). `codeql.yml` reads the pull request's
  changed file names, which its author chose, and decides whether any is a
  Rust input. A pull request with none reuses `main`'s Rust results (see
  [CodeQL](ci.md#codeql)). The scan for embedded files (`scan_repo`)
  runs only when no changed path is a Rust input, so every `.rs` file it
  reads is `main`'s code, not the author's; it is unit-tested against the
  repository's own includes.
  - Test and corpus: `scripts/tests/test_codeql_languages.py`,
    `scripts/tests/codeql_languages_corpus/` (files named `rust__<case>`
    or `norust__<case>`).
  - Oracle: Rust is analyzed exactly when some NUL-separated name is not
    UTF-8, ends in `.rs`, `.capnp`, `.proto`, `.cc` or `.h`, is named `Cargo.toml`, `Cargo.lock`
    or `rust-toolchain.toml`, sits under a `.cargo/` directory, is a `.js`
    file under `packages/plugin-sdk/embed/`, or is the
    workflow or one of the three scripts that choose and reuse, checked with string operations
    rather than glob patterns.

- **Rust result reuse** (`candidate_runs`, `earlier_commits`,
  `rust_job_succeeded` and `sarif_problem` in `scripts/codeql_reuse.py`). It reads GitHub API
  responses and SARIF that `main`'s own runs kept, not pull request
  content, so it isn't an untrusted boundary. Its output decides what a
  pull request uploads, though, so it is fuzzed the same way.
  - Test and corpus: `scripts/tests/test_codeql_reuse.py`,
    `scripts/tests/codeql_reuse_corpus/` (files named `runs__<case>`,
    `jobs__<case>`, `commits__<case>` or `sarif__<case>`), replayed and mutated both as
    bytes and as JSON values.
  - Oracle: explicit walks with exact type checks. A run qualifies only
    when its id is an integer and it is a completed run on `main` for the
    wanted commit from a push, the schedule or a manual run. Earlier commits
    are read only from a listing that starts at the base. A run is
    reused only when it has exactly one successful `Analyze (rust)` job.
    A SARIF file is accepted only when it is version 2.1.0, every run is
    from CodeQL, and every run carries the id `/language:rust`.

- **Visual approval carry-over** (`lock_only_parent`, `newest_run` and
  `ci_verdict_problem` in `scripts/ci_carry.py`). It reads GitHub API
  responses and the plan and `CI Gate` verdict that the same pull
  request's previous run kept. Those come from the pull request's own
  workflow, which its author controls on any push anyway, so it isn't an
  untrusted boundary. Its output decides whether a pull request's head
  re-reports its parent's results instead of running (see
  [Visual approval commits](ci.md#visual-approval-commits)), though, so it
  is fuzzed the same way.
  - Test and corpus: `scripts/tests/test_ci_carry.py`,
    `scripts/tests/ci_carry_corpus/` (files named `commit__<case>`,
    `runs__<case>` or `verdict__<case>`), replayed and mutated both as
    bytes and as JSON values.
  - Oracle: explicit walks with exact type checks. A commit qualifies only
    when it has exactly one parent with a 40-hex id and exactly one file,
    `ui/visual/baselines.lock`, `modified` with no `previous_filename`. The
    parent run is the `pull_request` run for the parent commit from the
    same head repository and branch with the largest `created_at` and id,
    among runs with positive integer `id` and `run_attempt` and a string
    `status`. A verdict passes only when its run id and attempt are that
    run's, both step outcomes are `success`, every stranded job is an OS
    leg job, the jobs are exactly the plan's plus `plan`, each with a
    string result, `plan` succeeded, and every job but `ui-visual` succeeded
    when the plan expects it and was skipped otherwise.

- **Missing-runner recovery** (`queued_pr`, `pr_run_attempt`,
  `run_lineage`, `newer_run`, `stranded_jobs`, `not_acquired`, `pr_head`,
  `enqueues_since_head`, `first_enqueue_on_head`, `gate_run`,
  `stranded_job`, `gate_passed` and `previous_queue_run` in
  `scripts/merge_queue_requeue.py`). It reads GitHub API responses about
  a failed merge-group or pull request run, not pull request content, so
  it isn't an untrusted boundary. Its output decides whether a pull
  request goes back in the queue, a run is re-run, or `CI Gate` passes
  without the macOS job, though, so it is fuzzed the same way.
  - Test and corpus: `scripts/tests/test_merge_queue_requeue.py`,
    `scripts/tests/merge_queue_requeue_corpus/` (files named
    `run__<case>`, `runs__<case>`, `jobs__<case>`, `annotations__<case>`,
    `pr__<case>` or `timeline__<case>`, trimmed from the run that removed #604 from the
    queue), replayed and mutated both as bytes and as JSON values.
  - Oracle: explicit walks with exact type checks. A run counts only when
    it is a failed or cancelled `merge_group` run of `ci.yml` in this
    repository on a `gh-readonly-queue/main/pr-<n>-<40 hex>` branch. A
    pull request run's attempt counts only when the run is a failed
    `pull_request` run of `ci.yml` whose base repository is this one and
    whose `run_attempt` is an integer of at least 1. A run's lineage
    needs a non-empty head repository and branch and a `run_number` of at
    least 1; a run listing supersedes it only when every entry is an
    object with an integer `run_number` and one from the same head
    repository has a larger number. Jobs
    qualify only when every job that didn't succeed or skip is a follower
    job or was cancelled with no runner and no steps. The annotation check
    needs a `failure` annotation naming the not-acquired runner. A pull
    request qualifies only when it is open, `draft` is `false`, auto-merge
    is unset and its head is a full commit id in this repository. Enqueues
    are counted after the last `committed` or `head_ref_force_pushed`
    event, and the first entry on the head is the first
    `added_to_merge_queue` event after it, which needs a
    `YYYY-MM-DDTHH:MM:SSZ` `created_at`. For `CI Gate`, a run counts only when it is a `pull_request` or
    `merge_group` run of `ci.yml` in this repository with a non-empty head
    branch; a job is stranded only when exactly one job has its name (or
    `<caller> / <name>`) and it completed `cancelled` with no runner and
    no steps; the gate passed only when a job named `CI Gate` (or
    `<caller> / CI Gate`) succeeded; and a pull request's previous merge
    group is the queue-branch run for that pull request with the largest
    `run_number` below the current one and a `created_at` no earlier than
    that first entry, across listing pages whose every entry has an
    integer `id` and `run_number`, a string head branch and a timestamp
    `created_at`.

- **Pull request lanes** (`active_runs`, `queue_holds_runners`, `lane_loads` and
  `slot_loads` in `scripts/ci_lanes.py`). It reads GitHub API responses about this
  repository's active CI runs and their jobs, so it isn't an untrusted
  boundary. Its output decides which lane each pull request job waits in
  and whether lanes are lent (see [Pull request lanes](ci.md#pull-request-lanes)),
  though, so it is fuzzed the same way.
  - Test and corpus: `scripts/tests/test_ci_lanes.py`,
    `scripts/tests/ci_lanes_corpus/` (files named `runs__<case>` or
    `jobs__<case>`, trimmed from the runs waiting on 11 November 2026),
    replayed and mutated both as bytes and as JSON values.
  - Oracle: explicit walks with exact type checks. A listing is unreadable
    when any run lacks an integer `id` or a string `event` or `status`, or
    any job lacks a string `name` or `status`. A run counts only when it is
    a `ci.yml` run in this repository with a queued, in-progress, pending,
    waiting or requested status; a `merge_group` one is listed for its jobs.
    A merge group holds the queue when its job list is empty or any job
    with one of those statuses doesn't have "report only" in its name.
    A job counts toward a lane only when its status is one of those and its
    name ends in `· lane` and a lane number below 54 with no leading
    zero, split off with `rpartition` and checked digit by digit.
    It counts toward a CodeQL or ClusterFuzzLite slot on the same terms,
    with a name that ends in `· slot`, the pool, a hyphen and a number
    below the pool's size.

- **Workspace-only manifest changes** (`workspace_manifest_scope` in
  `scripts/ci_plan/plan.py`). It reads the root `Cargo.lock` and
  `Cargo.toml` at a pull request's merge base and head. The pull request's
  author controls the planner on any push anyway, so it isn't an untrusted
  boundary. Its output decides whether a manifest change runs only the
  members it touches instead of the full suite (see
  [Stage 1: affected checks](ci.md#stage-1-affected-checks)), though, so
  it is fuzzed the same way.
  - Test and corpus: `ManifestScopeFuzzTests` in
    `scripts/tests/test_ci_plan.py`, `scripts/tests/manifest_scope_corpus/`
    (files named `lock__<case>` or `root__<case>`, each a JSON object with
    `path`, `base` and `head`), replayed and mutated by lines and bytes.
  - Oracle: for `Cargo.lock`, canonical JSON of every top-level key but
    `package` and of the entries with a `source`, in order, must match, and
    source-less entries need unique string names; the result is the names
    whose entries differ, all workspace members. For `Cargo.toml`, putting
    the base's `members` and changed `[workspace.dependencies]` entries back
    into the head must give the base, members may only be added, and each
    changed dependency is a path (no `git` or `registry`) to a member's
    directory under that member's name. Anything else, and any file that
    does not parse, is the full suite.

- **Dependency cache pruning** (`parse_units`, `unit_dir` and
  `lock_crates` in `scripts/cargo_cache.py`). A job that saves a Cargo
  cache reads the messages its builds printed and the repository's
  lockfiles, and deletes every cached unit and crate file they don't name
  (see [Caches](ci.md#caches)). Both come from `main`'s own build, so they
  aren't an untrusted boundary, but the stream also carries test output,
  and what the readers return decides what is deleted, so they are fuzzed
  the same way.
  - Test and corpus: `scripts/tests/test_cargo_cache.py`,
    `scripts/tests/cargo_cache_corpus/` (files named `messages__<case>`,
    recorded from Cargo and rewritten for Windows paths, or
    `lock__<case>`), replayed and mutated as bytes and, for messages, as
    JSON values.
  - Oracle: an independent walk with exact type checks. A line counts only
    when it is a JSON object whose `reason` is `compiler-artifact` (its
    `filenames`) or `build-script-executed` (its `out_dir`) and whose
    `package_id` is a non-empty string not starting with `path+`; of each
    string path, split on both separators, the unit is the prefix up to the
    last `build/<package>/<16 lowercase hex>`. A lockfile is refused unless
    it is UTF-8 TOML with a `package` array of tables whose registry or
    sparse entries each have a non-empty name and version without a path
    separator.

- **Mutation testing waiting list** (`parse_state` in
  `scripts/mutation_plan.py`). The nightly Rust mutation run reads the
  `state.json` its last scheduled run stored, through the GitHub API, and its
  paths and commits become git arguments (see
  [Mutation testing](ci.md#rust)). Paths must be relative `.rs` files with
  no `..`, commits full SHAs, and anything else fails the run.
  - Test and corpus: `scripts/tests/test_mutation_plan.py`,
    `scripts/tests/mutation_state_corpus/` (files named `ok__<case>` or
    `bad__<case>`), with 20,000 mutations of them.
  - Oracle: the test's own reading of the format, character by character,
    must accept and refuse the same documents, and an accepted one must read
    back the same after it is written.
- **Mutation testing start commit** (`choose` in
  `scripts/mutation_base.py`). The nightly mutation workflows read the
  commit of their last successful run from the GitHub API and diff `main`
  against it (see [Mutation testing](ci.md#mutation-testing)). The answer
  is checked before git sees it.
  - Test and corpus: `scripts/tests/test_mutation_base.py`,
    `scripts/tests/mutation_base_corpus/` (files named `sha__<case>`),
    replayed and mutated as bytes.
  - Oracle: a candidate is accepted only when, with surrounding whitespace
    removed, it is exactly 40 characters, each a lowercase hex digit,
    checked character by character rather than with a pattern. git is
    asked about nothing else, and the first such candidate git confirms
    wins.

- **ClusterFuzzLite artifact lookup** (`newest_artifact` in
  `scripts/cflite_artifacts.py`). Every fuzzing run finds each target's
  corpus and the coverage report with one listing of the artifacts by
  name (see [Artifact lookups](#artifact-lookups)). The listing names
  artifacts that `main`'s scheduled runs uploaded, not pull request
  content, so it isn't an untrusted boundary. Its answer decides where the
  job's token is sent, though, so it is fuzzed the same way.
  - Test and corpus: `scripts/tests/test_cflite_artifacts.py`,
    `scripts/tests/cflite_artifacts_corpus/` (files named
    `artifacts__<case>`, trimmed from a real listing), replayed and
    mutated both as bytes and as JSON values.
  - Oracle: an explicit walk with exact type checks. The first entry
    wins whose `id` is a positive integer, whose `name` is the one asked
    for, whose `expired` is `false` and whose `archive_download_url` is
    exactly `<listing>/<id>/zip` on this repository's API.

### CLA check (Python)

- **CLA checker** (`scripts/cla_check.py`). It reads the workflow event
  (including the head a `workflow_run` names and the check a `check_run`
  re-run names), the pull request, its commit
  and comment pages, the co-author query answer, the lists of pull requests
  that contain the head commit or come from the head branch, the
  signature file, the git objects it creates when the first signature
  starts the signature branch, the reactions it adds to signing
  comments, the check runs it creates, a commit's combined status, and
  the rules that apply to that branch,
  and decides who still has to sign. Logins, comment bodies and commit
  metadata in them are chosen by contributors.
  - Test and corpus: `scripts/tests/test_cla_check.py`,
    `scripts/tests/cla_check_corpus/` (files named `<kind>__<case>`).
  - Oracle: an independent field-by-field reading of each document, which
    refuses any account whose login does not fit its type (`[bot]` logins
    only for bot accounts). For fuzzed commit pages, the unsigned accounts
    are exactly the pull request author and linked commit authors and
    co-authors, minus the allowlisted bots, the assistant accounts and the
    signed ids. The comment mentions only them and links only to the CLA.

### Maintainer review (Python)

- **Maintainer review check** (`scripts/maintainer_review.py`). It reads
  the workflow event (the head a `workflow_run` names, a merge group's
  head, the check a `check_run` re-run names), collaborator permission
  answers, and the pull request's review and changed-file pages, and
  decides whether an outside pull request may merge. Logins, branch names
  and file paths in them are chosen by contributors. It shares the CLA
  checker's JSON readers and pull request parsers.
  - Test and corpus: `scripts/tests/test_maintainer_review.py`,
    `scripts/tests/maintainer_review_corpus/` (files named
    `<kind>__<case>`).
  - Oracle: an independent field-by-field reading of each document, which
    refuses absolute paths, `..` segments and accounts whose login does not
    fit their type. For fuzzed file pages, the flagged paths are exactly
    those an independent reading of the sensitive prefixes, names and
    missing diffs selects, and each listed path stays inside one code span
    in the summary.

### Signed commits (Python)

- **Signed commits check** (`scripts/signed_commits.py`). It reads the
  workflow event (the head a `workflow_run` names, a merge group's head,
  the check a `check_run` re-run names), the pull request with its base
  and default branch, and its commit pages with GitHub's verification of
  each commit, and writes a comment from them. Branch names, logins, titles
  and commit messages in them are chosen by contributors. It shares the CLA checker's JSON readers and comment
  page parser and the maintainer review check's event and pull request
  readers.
  - Test and corpus: `scripts/tests/test_signed_commits.py`,
    `scripts/tests/signed_commits_corpus/` (files named `<kind>__<case>`).
  - Oracle: an independent field-by-field reading of each document, which
    refuses a `verified` that isn't a boolean, a `reason` that isn't
    lowercase letters and underscores, and a default branch name the
    re-sign command could not quote safely. For fuzzed commit pages, the comment
    lists exactly the commits the independent reading finds unverified,
    each table row keeps its two cells, and the only link is GitHub's
    signing guide.

### Project status (Python)

- **Project status** (`scripts/project_status.py`). It reads the workflow
  event (the head a `workflow_run` names, the milestone a `milestone` event
  closes, the issue an `issues` event names) and the GraphQL answers for
  the pull request's state, the project's Status field, a milestone's pages
  of items, the issues a pull request closes and the items it writes or
  archives, plus the REST issue (state, labels, assignees and milestone due
  date) and its issue field values.
  Branch names and logins in the event are chosen by contributors. It
  shares the CLA checker's JSON readers and the maintainer review check's
  event reader and pull request lookup.
  - Test and corpus: `scripts/tests/test_project_status.py`,
    `scripts/tests/project_status_corpus/` (files named `<kind>__<case>`).
  - Oracle: an independent field-by-field reading of each document, which
    refuses unknown pull request states, non-boolean flags, node ids
    outside GitHub's id characters, a Status field that isn't single
    select, two options with one name, and malformed page cursors; keeps
    only items on the one project; and tells a GraphQL error response apart
    from a malformed one. For issues it refuses pull requests, unknown
    states, label names longer than GitHub allows, a Priority value that
    isn't single select, dates that aren't `YYYY-MM-DD`, and closing issues
    in other repositories.

### Coverage gate (Python)

- **Coverage report and diff readers** (`parse_lcov` and `parse_diff` in
  `scripts/coverage_gate.py`). CI Gate reads the LCOV reports and the
  change's hunk headers that the pull request's own run uploaded, so a
  pull request chooses their bytes.
  - Test and corpus: `scripts/tests/test_coverage_gate.py`,
    `scripts/tests/coverage_gate_corpus/` (files named `<kind>__<case>`).
  - Oracle: an independent reading of each report record and hunk header
    with full-line patterns, and of each `SF:` path by walking its
    segments. Every path the module keeps is relative to the repository
    and never climbs out of it, and every hit count is a non-negative
    integer.
  - The Codecov upload sends only what this parser accepted:
    `--export` writes each parsed report back out, and a test checks that
    the written report reads back the same.
- **JUnit test results reader** (`parse_junit` in `scripts/coverage_gate.py`).
  The Codecov upload reads the JUnit reports the pull request's own run
  uploaded, so a pull request chooses their bytes.
  - Test and corpus: the same test file and corpus (`junit__<case>`).
  - Oracle: the boundary's contract, since the standard library has no
    second XML parser. A report with a document type declaration reads as
    empty. Every kept name is one line of safe characters within its
    limit. Durations are finite and in range. Failure text appears only on
    a failed or errored case. The report the export writes reads back to
    the same test cases.
- **Bundle file selection** (`select_bundle_files` and `export_bundles` in
  `scripts/coverage_gate.py`). The Codecov upload reads the built bundles
  the pull request's own run uploaded, so a pull request chooses their file
  names and sizes.
  - Test and corpus: the same test file and corpus (`bundle__<case>`, one
    `<size>` tab `<path>` line per file).
  - Oracle: a second selection that splits each path into segments instead
    of matching one pattern. Kept paths never start with `/`, climb with
    `..` or hold a backslash, and the kept files stay within the count and
    size limits. Symbolic and hard links are never followed or copied.

### Sealed CI reports (Python)

- **Collector and token answers** (`parse_token_answer`,
  `parse_upload_answer`, `parse_unkept_answer`, `refusal_text` and
  `unpack` in `scripts/sealed_report.py`). The fuzzing and OSV advisory workflows send
  their private output to the diagnostics collector
  ([ADR](../adr/sealed-ci-reports.md)). The client reads GitHub's identity
  token answer, the collector's answer to an upload, a refusal from the
  collector or Cloudflare's edge (summarized into the public job log), and
  the archive it reads back.
  - Test and corpus: `scripts/tests/test_sealed_report.py`,
    `scripts/tests/sealed_report_corpus/` (`token/`, `upload/`, `unkept/`,
    `origin/`, `refusal/`),
    replayed and mutated as bytes, plus an upload and read-back against a
    local stand-in.
  - Oracle: a token only when `value` splits into three non-empty
    base64url segments within 8 KiB; an upload answer only when its `id` is
    a lowercase version-4 UUID checked group by group, its `kind` is the
    one sent, `expires_at` is a positive integer (not a boolean) and `url`
    is exactly `<origin>/sealed/<id>`. An answer to an upload the
    collector did not keep only when it is an object with exactly `kept`
    (the boolean `false`) and `kind` (the one sent). An edge body of `error code: NNNN`
    with three to five ASCII digits is logged as
    `edge refusal, error code NNNN`; a collector refusal is logged as its
    `error` and `reason` when each is 1 to 80 characters of lowercase
    letters, digits, spaces, dots and hyphens; anything else is logged as
    `no readable reason`. Archives are extracted with Python's `data`
    filter, so a member that climbs out of the folder or is a link or
    device is refused, and packing keeps regular files only.

### Diagnostics collector Worker

The tests and corpora live in `tools/diagnostics-collector/`.

- **`/triage` admission** (`admitBatch` in `triage.ts`). It parses the
  report-derived batch and prices it against the daily neuron budget.
  - Test and corpus: `triage-admit.fuzz.test.ts`, `corpus/triage_admit/`.
  - Oracle: a refusal has a cause. An admitted prompt is the re-serialized
    batch, after the Worker's own open-issue list when there is one. The
    batch fits the size cap and the prompt fits the context window, and the
    reservation covers the call's worst case.
- **Triage now reply reader** (`proposalFor` in `dashboard/triage-now.ts`).
  It reads the model's reply about one report into the issue or
  attachment a member may file from the report page.
  - Test and corpus: `triage-now.fuzz.test.ts`, which replays and mutates
    the plan validator's corpus (`scripts/tests/diagnostics_plan_corpus/`)
    and builds plans from hostile values; `triage-now.test.ts` covers the
    Workers runtime's reading of numbers.
  - Oracle: the ingest run's plan validator
    (`tools/diagnostics-collector/scripts/validate_plan.py`, through
    `scripts/tests/diagnostics_plan_oracle.py`) with that report as its
    whole batch. Both must propose the same attachment, or the same issue
    title, labels and filed body, or nothing. The reader may refuse more:
    replies over its length cap, JSON nested deeper than its cap, and
    `NaN` or `Infinity`, which Python's JSON reader accepts.
- **Ingest cursor body** (`parseCursor` in `ingest-cursor.ts`). It is the
  body `POST /report/cursor` stores, and decides where the next ingest run
  starts.
  - Test and corpus: `ingest-cursor.fuzz.test.ts`,
    `corpus/ingest_cursor/`.
  - Oracle: a cursor exactly when the body is a JSON object whose `since`
    is a safe non-negative integer, and whose `after` (absent or null
    meaning empty) is a string of at most 1,024 characters with no control
    characters.
- **B2 upload receipt** (`parseB2UploadReceipt` in `worker.ts`). It reads
  the file ID the diagnostics queue uses to download the stored report.
  - Test and corpus: `b2-receipt.fuzz.test.ts`, `corpus/b2_receipt/`.
  - Oracle: a JSON object up to 64 KiB whose top-level `fileId` contains
    1 to 256 visible ASCII characters. The reader keeps that exact ID.
- **B2 error-code reader** (`b2ErrorCode` in `worker.ts`). It picks the
  `code` out of a B2 error body for logs and authenticated responses.
  - Test and corpus: `b2-error.fuzz.test.ts`, `corpus/b2_error/`.
  - Oracle: nothing, or exactly the body's own `code` when it is a 1–40
    character lowercase identifier.
- **GitHub Actions identity token** (`parseJwt`, `parseJwks` and
  `ciIdentity` in `ci-identity.ts`). Anyone can send a bearer token to the
  [sealed report](../adr/sealed-ci-reports.md) routes `/ci/sealed/…`; the
  verified claims decide which workflow a report is filed under and whether
  it is accepted. The key set comes from GitHub, but it decides which
  signatures pass, so it is read with the same care.
  - Test and corpora: `ci-identity.fuzz.test.ts`, `corpus/ci_token/`,
    `corpus/ci_jwks/` and `corpus/ci_claims/`; `sealed.test.ts` checks
    real signatures, the key cache and the routes.
  - Oracles: written with Node's base64url decoder and string splitting
    instead of the module's patterns. A token is three base64url segments
    within 8 KiB, with an RS256 header that has a valid `kid`, no `crit`
    and no `typ` but `JWT`, a JSON object payload and a 256- or 512-byte
    signature. A key set keeps each RSA signing key with a 2048- to
    4096-bit modulus and a short exponent, and drops a key ID listed twice.
    Claims pass only from GitHub's issuer, for this audience and
    repository, unexpired, with `workflow_ref` naming a workflow file of
    the same repository at a `refs/heads/` ref equal to `ref`, any
    `job_workflow_ref` (a reusable workflow) equal to it, a commit
    `sha`, and decimal run numbers.
  - The report body, up to 32 MiB, is encrypted and stored as it came. It
    is also unpacked once to index it for agents, by the sealed archive
    reader and index under [Diagnostics MCP server](#diagnostics-mcp-server).
- **Sealed report lifetimes** (`parseSealedMeta`, `decodeAdvisoryPage`,
  `nextPageUrl`, `trackRecords` and `parseRecords` in `sealed-meta.ts`).
  An upload's `X-Sealed-Meta` header decides whether the collector keeps
  the report and which crash signatures it tracks. GitHub's repository
  advisory listing and its `Link` header decide when a triage report is
  deleted ([ADR](../adr/sealed-report-lifetimes.md)).
  - Test and corpora: `sealed-meta.fuzz.test.ts`, `corpus/sealed_meta/`,
    `corpus/advisory_page/` and `corpus/link_header/`; `sealed.test.ts`
    checks the routes and the cron.
  - Oracles: written with character walks and string searches instead of
    the module's patterns. A header is accepted only as at most 8 KiB of a
    JSON object with a boolean `actionable`, an optional boolean `retires`
    and at most 64 distinct 64-digit lowercase hex `signatures`, and no
    other key; an absent header reads as actionable, retiring, with no
    signatures. An advisory is read only with
    a well-formed GHSA ID, a known state and a string description of at
    most 64 KiB; its signatures are the markers found by search, each
    once, and its end is `closed_at` or `published_at` by state. A next
    page is followed only from a `rel="next"` entry whose URL stays under
    the listing's own path. A report's expiry is its kind's cap unless
    every signature is on an advisory and all of those have ended; then it
    is the smaller of the cap and the latest end plus the grace.
- **Usage check-in body** (`parseCheckin` in `checkin.ts`). It is the body
  anyone can send to `POST /checkin`, and decides what a check-in row
  stores and which install ID is hashed into the install key.
  - Test and corpus: `checkin.fuzz.test.ts`, `corpus/checkin/`.
  - Oracle: a check-in exactly when the body is at most 1,024 characters
    of JSON naming an object with exactly the five fields, a lowercase
    version-4 UUID checked by position, and version, platform and kind
    tokens checked character by character.
- **Diagnostics report body** (`parseSubmit` in `submit.ts`). It is the
  body anyone can send to `POST /submit`, read under the 1 MiB cap while
  it streams (`readCapped`), and decides what report is stored in B2.
  - Test and corpus: `submit.fuzz.test.ts`, `corpus/submit/`.
  - Oracle: a report exactly when the body is JSON naming an object whose
    trigger (1–64 characters), version (at most 64, not all whitespace)
    and OS (at most 64) are strings, whose `archived_at_unix_ms` is absent
    or a number, and whose `events` is an array of at most 1000 objects
    with no string `message`, `level` or `target` over 8,000, 32 or 256
    characters. An admitted report equals the parsed body, less a
    `telemetry` section the telemetry oracle (below) refuses.
- **Report telemetry section** (`telemetryRefusal` and `telemetryOf` in
  `report-telemetry.ts`). It is the `telemetry` object inside a submitted
  report: per-minute totals of the client's units of work and its failed
  and slowest units, which the dashboard, triage and the MCP server read
  back.
  - Test and corpus: `report-telemetry.fuzz.test.ts`,
    `corpus/report_telemetry/`.
  - Oracle (`test-support/telemetry-oracle.ts`, shared with the submit
    test): a section exactly when `interval_ms` is a whole number from 1
    to 3,600,000, `minutes` holds at most 16 objects, oldest first and
    starting at least `interval_ms` apart, whose `start_unix_ms` and end
    are dates (at most 8.64e15), with an optional `overflow` and at most
    128 series, `failed` (newest first, none ending `ok`) and `slowest`
    (slowest first) hold at most 64 units each, and `trimmed`, when
    present, is a boolean; every row has a
    `kind` and `outcome` of 1 to 32 characters, an optional `plugin` and
    `op` of at most 400, an optional status from 100 to 599 and whole
    counts and durations of at most 2^48 (a series counts at least one
    unit and its median, 95th percentile, longest and total never
    decrease in that order), and every unit ends at a date and has a 32-digit and a
    16-digit lower-case hex id; and its JSON serializes to at most
    131,072 characters. Admitted sections are totalled over the window and
    the totals checked against the minutes.
- **Report lookup body** (`parseLookupInput` in `report-access.ts`). It
  is the body anyone can post to `/lookup` and `/lookup/delete`, as JSON
  or a form, and names the report a code is checked against and whether a
  form confirmed a deletion.
  - Test and corpus: `report-access.fuzz.test.ts`, `corpus/lookup_input/`
    (each seed's first line is the `Content-Type`).
  - Oracle: a request exactly when the body is at most 1,024 characters
    and is either a JSON object with exactly the string fields `report_id`
    and `access_code`, or a form (decoded by the test's own reader) with
    those two once each and at most `confirm=yes` besides; the ID, trimmed
    and lowercased, is a version-4 UUID checked by position, and the code,
    normalized by regular expressions, is 16 Crockford base32 characters.
- **B2 version listing** (`decodeVersionPage` in `dashboard/storage.ts`).
  It reads B2's `b2_list_file_versions` answer for one object, and its
  result is every file version a deletion removes.
  - Test and corpus: `report-access.fuzz.test.ts`, `corpus/b2_versions/`.
  - Oracle: exactly the string `fileId`s of the entries whose `fileName`
    is the object's key, in order, and more to read exactly when
    `nextFileName` is that key and `nextFileId` a string.
- **Sender's network** (`clientNetwork` in `client-network.ts`). The
  address in `CF-Connecting-IP` picks the per-minute limit a request to an
  open route counts against.
  - Test and corpus: `client-network.fuzz.test.ts`, `corpus/client_network/`.
  - Oracle: a reader that splits the address by hand names the same network,
    everything it can't read is `unknown`, and every spelling of one IPv6
    address gets one key.
- **Hosted demo run event** (`parseDemoRunEvent` in `demo-runs.ts`). It is
  the value the demo Worker passes to the collector's `DemoRuns`
  entrypoint over its service binding (no public route), and decides what
  a `demo_runs` row stores.
  - Test and corpus: `demo-runs.fuzz.test.ts`, `corpus/demo_run/`.
  - Oracle: an event exactly when the value is an object with exactly its
    kind's keys, a lowercase version-4 UUID checked group by group, a
    version of `[0-9A-Za-z._+-]` checked character by character, whole
    times from 2020 to 2100 with the hard stop after the start and at most
    six hours later, a whole startup of 0 to 600 seconds, a stop between
    the start and a day after the hard stop, and one of the demo's six end
    reasons.

### Global catalog Worker

The tests and corpora live in `tools/catalog/` (see the
[global catalog ADR](../adr/global-catalog.md)).

- **Sign-in body** (`parseSessionRequest` and `sessionFailure` in
  `session.ts`). It is the one body the Worker reads without a token, and
  decides which key gets one.
  - Test and corpus: `session.fuzz.test.ts`, `corpus/session_request/`.
  - Oracle: `node:crypto` and an independent reading of the body. A body is
    accepted exactly when it is an object with the five fields, a 32-byte
    key and a 64-byte signature in canonical base64url and whole numbers;
    it earns a token exactly when its time is within five minutes, its
    text's hash starts with 18 zero bits and its signature verifies.
- **Key registration and signing headers** (`registrationFailure`,
  `parseSignedHeaders` and `signedFailure` in `contributor.ts`). They
  decide which key may contribute and whether a key vouches for a body.
  - Test and corpus: `contributor.fuzz.test.ts`,
    `corpus/register_request/`, `corpus/signed_headers/`.
  - Oracle: `node:crypto` and an independent reading of the headers. A
    registration passes exactly when its time is within five minutes, its
    text's hash starts with 24 zero bits and its signature verifies.
    Headers parse exactly when the key and signature are canonical
    base64url of 32 and 64 bytes and the time is plain digits up to
    2^53 - 1; they vouch for a body exactly when the time is within five
    minutes and the signature over the address, key, time and the body's
    SHA-256 verifies.
- **Fingerprint offers** (`parseOfferRequest` in `fingerprint-offer.ts`).
  It reads what a plugin says it holds, which decides what the catalog asks
  it to upload and what the print is filed under.
  - Test and corpus: `fingerprint-offer.fuzz.test.ts`,
    `corpus/fingerprint_offer/`.
  - Oracle: an independent reading of every accepted offer. One to eight
    identifiers, each a fixed point of normalization, sorted and without
    repeats; a part inside its count; a 32-byte digest in canonical
    base64url; a hash count within the cap and a duration within ten
    seconds of what the hashes span; subjects in one spelling. A body
    yields one entry per offer it lists, a bad offer is refused in its
    place, and bodies built only from valid values are accepted whole.
- **Edition claims** (`parseClaimRequest` in `edition-claim.ts`). It reads
  what a plugin says its stores say, which is published to every library
  once two agree.
  - Test and corpus: `edition-claim.fuzz.test.ts`, `corpus/edition_claim/`.
  - Oracle: an independent reading of the format's limits. Every accepted
    claim has a source of a public form, one to eight identifiers that are
    fixed points of normalization with the leading one first, and only known
    facts within their bounds, and its stored text reads back the same. A
    bad claim is refused in its place, and bodies built only from valid
    values are accepted whole.
- **Catalog manifest** (`parseManifest` in `storage.ts`). It reads
  `manifest.json`, which the Open Library import writes and the import and
  every lookup read back from the bucket. Its list of replaced generations
  decides which files are deleted.
  - Test and corpus: `catalog-manifest.fuzz.test.ts`,
    `corpus/catalog_manifest/`.
  - Oracle: an independent reading. Every file is in its generation's
    folder, first keys do not fall, the changes are not relative to
    themselves, and no replaced generation is a live one.
- **Contributed manifests** (`parseClaimManifest` in `claim-files.ts`). It
  reads `contributed/manifest.json`, which the claim fold writes and the
  fold and every lookup read back from the bucket.
  - Test and corpus: `claim-manifest.fuzz.test.ts`,
    `corpus/claim_manifest/`.
  - Oracle: an independent reading. Every file has a path of its set and
    shard and a positive size, shards rise without repeats, and what is
    accepted is written back to a manifest that reads the same.
- **Uploaded prints** (`parsePrint` in `prints.ts`). It reads the bytes of
  a contributed fingerprint.
  - Test and corpus: `prints.fuzz.test.ts`, `corpus/prints/` (hex).
  - Oracle: an independent reading accepts exactly the same bodies (the
    algorithm byte, then one to 3 million whole big-endian hashes) and
    gives the same hashes, and `printBytes` spells them back to the same
    bytes. The comparison of two prints matches a bit-by-bit count over
    the same alignments.
- **Fingerprint manifests** (`parseFingerprintManifest` in
  `fingerprint-files.ts`). It reads `fingerprints/manifest.json`, which the
  fold and the merge write and both, the lookup and the match read back
  from the bucket.
  - Test and corpus: `fingerprint-manifest.fuzz.test.ts`,
    `corpus/fingerprint_manifest/`.
  - Oracle: an independent validator (version 1, at most 16 layers with
    distinct names of lowercase letters, digits and dashes, a sequence no
    less than the layer count, whole sizes and row counts in range, and one
    shard size per value of the layer's 1 to 12 shard bits; at most 4
    merges, each over 2 to 8 published layers that are not marked `apart`
    and that no other merge names,
    with no more shard sizes than its bits allow; at most 16 retired
    layers; no name used twice) accepts exactly
    the same documents and yields the same sequence, layers, merges and
    retired layers, and
    `fingerprintManifestBytes` spells an accepted manifest so that it reads
    back the same.
- **Published fingerprint files** (`readPrintPrefix`, `readPrintRow`,
  `readPostings`, `readPrintsFile` and `readPostingsFile` in
  `fingerprint-files.ts`). They read a layer's prints file and its
  postings files, Parquet files the fold or the merge wrote, back from the
  bucket for every lookup and match and, whole, for a merge.
  - Test and corpus: `fingerprint-layer-files.fuzz.test.ts`,
    `corpus/fingerprint_files/` (hex; two small files from the Worker's own
    writers).
  - Oracle: read whole, the seeds give exactly the rows they were written
    from, which the test computes again by formula. With bytes changed, cut
    or added, a reader may refuse the file by throwing, and whatever it
    returns is still usable: digests of 32 bytes under the prefix asked
    for, counts and positions in range, lists of subject strings, no more
    postings than the limit and no more row groups than the budget. The
    whole-file readers return only what a merge can write again: prints
    with rising digests and 1 to 256 subjects, and postings whose hashes
    do not fall and stay inside the shard, of prints the layer has.
- **Snappy pages** (`snappyDecode` in `snappy.ts`). It unpacks each page
  of a published Parquet file (fingerprints, the identifier index, names,
  records and vectors). The Parquet library's own decoder trusts the
  lengths in a stream, and a damaged one keeps it looping for seconds, so
  every reader uses this one, whose work is bounded by the page's two
  sizes (`parquet-pages.test.ts` holds each reader to it).
  - Test and corpus: `snappy.fuzz.test.ts`, `corpus/snappy/` (plain files
    the test compresses with the Parquet writer's compressor).
  - Oracle: the seeds decode to their plain bytes. A damaged stream is
    refused with `SnappyError` or decodes to exactly what the library's
    decoder gives for it, at the length asked for.
- **Clips to match** (`parseClip` in `prints.ts`). It reads the bytes of
  the clip a match request sends.
  - Test and corpus: `clips.fuzz.test.ts`, `corpus/clips/` (hex).
  - Oracle: an independent reading accepts exactly the same bodies (the
    algorithm byte, then 60 to 1,000 whole big-endian hashes) and gives
    the same hashes. The comparison of a clip with a stretch of a print
    (`clipError`) matches a bit-by-bit count over the same alignments,
    with the clip inside the stretch or hanging over either end.
- **Resumable gzip decoder** (`inflateRange`, `gzipHeader` and
  `checkGzipTrailer` in `inflate.ts`). It decodes the Open Library dumps a
  byte range at a time.
  - Test and corpus: `inflate.fuzz.test.ts` (Node project),
    `corpus/inflate/`.
  - Oracle: `node:zlib`. Valid streams, compressed at random levels and
    strategies and decoded in random-sized ranges with checkpoints in
    between, match zlib byte for byte and pass the trailer check.
    Corrupted streams either raise `InflateError` or decode to exactly what
    zlib decodes, and are accepted exactly when zlib accepts them.
- **Dump line parser** (`parseDumpLine` and `changedSince` in
  `ol-dump.ts`). It reads one line of an Open Library dump into a record or
  a skip reason. An import of changes first passes over the lines whose date
  is before a day, without parsing them.
  - Test and corpus: `ol-dump.fuzz.test.ts`, `corpus/ol_dump/`.
  - Oracle: an independent reading of the result. The id matches the
    line's key, text is trimmed and within its cap without a cut surrogate
    pair, lists are within their cap without duplicates, and every
    identifier is already in its normalized spelling. A kept description
    has the raw text's characters (spacing and control characters aside),
    plain lines and no more than its cap; a dropped one was empty or
    longer than the cap. A line is passed over exactly when its fourth
    field, split off and read as numbers, is a date before the day.
- **Identifier normalization** (`normalize` in `identifiers.ts`).
  - Test and corpus: `identifiers.fuzz.test.ts`, `corpus/identifiers/`.
  - Oracle: an accepted value is a fixed point of normalization and passes
    an independent check of its scheme (ISBN-13s recompute their check
    digit by the weighted sum; the others match their published patterns,
    and an id under a label the catalog does not know is the trimmed
    input in composed form, at most 128 bytes of well-formed text).
- **Name normalization** (`normalizeName`, `kindName` and `seriesPart` in
  `names.ts`). It turns a title, person or series name from the dump or a
  node's search into the spelling the name index hashes, and splits a
  series statement into the series' name and the book's place.
  - Test and corpus: `names.fuzz.test.ts`, `corpus/names/`.
  - Oracle: independent properties of the result. Only letters, digits
    and single spaces, no combining marks, lowercase, within its cap, and
    a fixed point of normalization; the phonetic form keeps the word count
    and codes ASCII words in a small alphabet. A person's or series'
    spelling keeps the charset and cap, and a person's leaves no two
    single-letter words side by side. A series statement's name is a
    trimmed piece of the input that still normalizes, and its place is a
    plain number the input wrote in digits or as a word.
- **Import parameters** (`parseImportParams` in `ol-import.ts`). It reads
  the Workflow payload that names the dumps an import fetches.
  - Test and corpus: `import-params.fuzz.test.ts`, `corpus/import_params/`.
  - Oracle: every accepted URL, read by the WHATWG URL parser, is HTTPS on
    an allowed host with no port, query, user or `latest` link, and the
    dumps (editions, authors, works) differ; an import of changes names
    all five dumps, another generation as its base and a real day; payloads
    made only of plainly valid values are accepted.
- **Latest dump address** (`dumpDay` in `ol-schedule.ts`). It reads the
  redirect Open Library answers with, which names the dump to import.
  - Test and corpus: `dump-location.fuzz.test.ts`, `corpus/dump_location/`.
  - Oracle: an accepted address, read by the WHATWG URL parser, is exactly
    the archive.org file of the editions dump of one real day.
- **Autocomplete bodies** (`parseNameRequest` in `name-request.ts`). It
  reads the body of an autocomplete request, and the text one of our own
  Workers passes to the `CatalogBooks` entrypoint.
  - Test and corpus: `name-request.fuzz.test.ts`, `corpus/name_request/`.
  - Oracle: an independent validator of the body's fields, which accepts
    exactly what the parser accepts (a prefix that folds to nothing may
    only be refused for its prefix), and the key's charset and cap.
- **Access tokens** (`verifyToken` in `access.ts`). It reads a catalog
  plugin's `Authorization` header.
  - Test and corpus: `access.fuzz.test.ts`, `corpus/access_token/` (seeds
    signed with `node:crypto`, outside the code under test).
  - Oracle: an accepted header's MAC is reproduced by an independent
    HMAC-SHA256 over its signed part, and its payload's JSON holds exactly
    the fields returned, unexpired.
- **Lookup bodies** (`parseLookupRequest` in `lookup-request.ts`). It reads
  the body of a batched lookup, and of a records request, whose prefixes
  are catalog ids' first 20 bits.
  - Test and corpus: `lookup-request.fuzz.test.ts`,
    `corpus/lookup_request/`.
  - Oracle: an independent validator accepts exactly the same bodies and
    yields the same distinct prefixes in order.
- **Public field queries and ranges** (`field-search.ts`). The seeds in
  `corpus/field_search/` and `field-search.fuzz.test.ts` check the allowlist,
  display shape, row bounds and request limits. A damaged directory cannot
  cause an oversized read. Generated sorted directories place a requested
  digest at and away from its expected position, including duplicate keys
  spanning the initial range. An independent row oracle checks that
  interpolation does not lose results.
  `corpus/field_updates/` exercises cumulative update lengths, duplicate IDs,
  deletions, lookup keys and truncated records in the same test file.
  `corpus/field_bitmap/` covers bitmap word boundaries. The oracle checks
  set membership, ordering, corrupt bit counts, padding and short reads.
- **Work projection checkpoints** (`scripts/field-batches.ts`). The
  mutation tests in `field-pack.test.ts` exercise a completed checkpoint
  and its hash-bound reduction receipts. Compact posting lists from
  `corpus/field_batch/` are compared with an independent check on order,
  shard, row bounds and list lengths. A damaged file cannot seal a release.
- **Title index** (`titleRange` and `parseTitlePage` in `title-index.ts`).
  Test and corpus are `title-index.fuzz.test.ts` and `corpus/title_page/`.
  The independent checks bound offsets and lengths, check the requested
  prefix and scheme, and decode every accepted work and person id.
- **Title, name, field, book and podcast search staging authorization** (`stageAllowed` in `title-stage.ts`).
  Test and corpus are `title-stage.fuzz.test.ts` and `corpus/title_stage/`.
  The oracle compares exact credentials, decimal deadlines and a separate
  list of allowed methods and paths, including at expiry.
- **Title join checkpoint** (`restoreJoin` in `scripts/title-scratch.ts`).
  Test and corpus are `title-pack.test.ts` and `corpus/title_checkpoint/`.
  Mutations receive a fresh checksum. Check namespace confinement, partition
  bounds, path components and rejection under a different snapshot.
  The packing test builds a two-part checkpoint, flips each byte of a
  completed partition marker and rejects missing final objects before reuse.
- **Vector bodies** (`parseVectorRequest` in `vector-request.ts`). It
  reads the body of a vector request: one model's name and the first 20
  bits of work ids.
  - Test and corpus: `vector-request.fuzz.test.ts`,
    `corpus/vector_request/`.
  - Oracle: an independent validator of the model's charset and length and
    of the prefixes accepts exactly the same bodies and yields the same
    model and distinct prefixes in order.
- **Vector manifests** (`parseVectorManifest` in `vector-files.ts`). It
  reads `vectors/manifest.json`, which an operator publishes from an
  embedding job that ran outside Cloudflare, and to which the embedding
  Workflow adds newer vectors.
  - Test and corpus: `vector-manifest.fuzz.test.ts`, `corpus/vector_manifest/`.
  - Oracle: an independent validator (version 1, a generation and at most
    eight model names of lowercase letters, digits and dashes, whole
    dimensions from 16 to 4,096, a whole text format from 1 to 65,535 and
    a revision of 32 hex digits where stated, and files named
    `ppp-fff.parquet` under the model's folder with non-falling first keys
    and positive sizes)
    accepts exactly the same documents and yields the same models and
    files.
- **Embedding-job output** (`parseVectorLine` in `vector-pack.ts`). It
  reads each `{"id", "vector"}` line an embedding job outside Cloudflare
  wrote, which `scripts/pack-vectors.ts` packs into vector files.
  - Test and corpus: `vector-line.fuzz.test.ts`, `corpus/vector_line/`.
  - Oracle: an independent validator (a 32-digit lowercase hex id and
    exactly the model's number of finite values, and for a nonzero vector
    a 32-bit scale that is neither 0 nor infinite) accepts exactly the
    same lines and yields the same key and values, which quantize within
    the int8 range.
- **Search bodies** (`parseSearchRequest` and `checkSearch` in
  `search-request.ts`). They read what someone typed into a search, from the
  REST route, the `search_books` tool and the `CatalogBooks` entrypoint.
  - Test and corpus: `search-request.fuzz.test.ts`, `corpus/search_request/`.
  - Oracle: an independent validator (only `text` and `limit`, a text of at
    most 1,600 characters with a word in it, a whole limit from 1 to 50)
    accepts exactly the same bodies, as a REST body and as a tool's
    arguments, and yields the same search.
- **Work jackets** (`coverInPage` in `work-covers.ts`).
  `work-covers.fuzz.test.ts` replays the abbreviated pages in
  `corpus/work_covers/`, padding and sealing them before mutating bytes.
  Reject damage, then recompute the digest and compare with a separate
  scan for exactly one matching suffix and a positive signed cover ID.
  `corpus/ol_dump/work-cover.txt` checks the public work input.
- **Edition read priorities** (`prioritiesInPage` in `work-editions.ts`).
  `work-editions.fuzz.test.ts` replays pages from `corpus/work_editions/`.
  A changed byte invalidates the page. After resealing the page, an
  independent scan checks the version, prefix, row count and complete
  work ID. Only one matching row with one to eleven distinct edition IDs
  can change the read order. The reader still checks each live work link.

- **Ranked queries and work projections** (`book-query.ts` and
  `book-evidence.ts`). The book REST route extends the basic search body
  with optional public fields. `book-query.fuzz.test.ts` replays and
  mutates `corpus/book_query/` and `corpus/book_evidence/`. It independently
  bounds query words, alternatives, field names, proof keys, range offsets,
  byte counts, part counts and collection identity. The library and catalog
  also replay the same expected hits in `corpus/book_query/shared.tsv`.
  `recommendation.ts` reads an optional binding argument. Mutations of
  `corpus/book_query/recommendation.tsv` check that only the exact opt-in
  can expand a recognized query. Replay the expected expansion in the
  optional third column and check that mutated popularity requests stay
  a single free-text search. Other text and filters survive unchanged.
  `corpus/search_request/recommend.json` keeps that flag off the public route.
- **Search manifests** (`parseSearchManifest` in `search-files.ts`). It reads
  `search/manifest.json`, which an operator publishes from a build that ran
  outside Cloudflare.
  - Test and corpus: `search-manifest.fuzz.test.ts`,
    `corpus/search_manifest/`.
  - Oracle: an independent validator of the names, the counts' bounds and the
    file sizes that follow from them accepts exactly the same documents.
- **Sharded search** (`parseRouting`, `splitLists` and `leafLocations`
  in `search-routing.ts`, `decodeDependencies` in `scripts/routed-deps.ts`).
  - Test and corpus: `search-routing.fuzz.test.ts`, `routed-pack.test.ts`,
    `corpus/search_routing/` and `corpus/search_dependencies/`.
  - Oracle: accepted manifests have bounded allocations, digest-only
    paths and consistent row, page and center sizes. Independent
    little-endian readers check group order, list lengths and cluster
    bounds. A character-by-character check validates the private
    dependency directory. Mutating a shard checkpoint invalidates it.
- **Search files** (`readCenters`, `findTerm`, `addPostings` and `SearchRows`
  in `search-files.ts`). They read the bytes of that build's files.
  - Test and corpus: `search-files.fuzz.test.ts`, `corpus/search_files/`
    (posting lists in hex).
  - Oracle: a posting-list decoder written by value rather than by bits
    yields the same weights. A search over files with damaged or missing
    bytes ends, and answers at most the books asked for, each with a work id,
    a title and a score from 0 to 1.
- **MCP requests** (`parseMcpRequest` in `mcp-request.ts`, tool arguments
  in `checkToolCall` in `mcp-tools.ts`). It reads the JSON-RPC body of an
  MCP POST and the `Mcp-Method`, `Mcp-Name` and `MCP-Protocol-Version`
  headers that must agree with it.
  - Test and corpus: `mcp-request.fuzz.test.ts`, `corpus/mcp_request/`.
  - Oracle: an independent reading of the 2026-07-28 transport rules
    gives the same outcome (call, notification or refusal) and, for a
    refusal, the same JSON-RPC code and HTTP status; headers are compared
    after base64 decoding.
  - Tool arguments: `mcp-tools.fuzz.test.ts`, `corpus/mcp_tool_call/`.
    An independent reading of each tool's argument names, types and
    lengths, and of catalog ids by their own alphabet, accepts exactly the
    same calls with the same values; identifier values and name requests
    go to `normalize` and `parseNameRequest`, fuzzed above against their
    own oracles, and a clip's hashes must be 60 to 600 numbers that are
    each their own unsigned 32-bit value. No argument may make
    `checkToolCall` throw.
- **Wikidata dump lines** (`parseEntityLine`, `mayBeBook`,
  `entityIdHint` and `parseBookLine` in `wikidata-dump.ts`). They read
  each line of Wikidata's JSON dump, which `scripts/filter-wikidata.ts`
  and the Wikidata import filter.
  - Test and corpus: `wikidata-line.fuzz.test.ts`, `corpus/wikidata_line/`.
  - Oracle: a separate walk of the same JSON re-derives the id, the
    authors, the normalized identifiers, the format (only when every
    known one agrees), the page count (only when there is one), the
    languages, translators and original work, and the other sites' ids;
    every string and list stays
    within its cap and every other value has its one spelling; the text
    checks never name another id than the parser or keep a line that is
    not a book.
- **LibriVox feed pages** (`parseLibrivoxPage` in `librivox-feed.ts`). It
  reads each page of LibriVox's catalog feed, which
  `scripts/pack-librivox.ts` turns into records.
  - Test and corpus: `librivox-page.fuzz.test.ts`, `corpus/librivox_page/`.
  - Oracle: a separate reading of the JSON accepts exactly the same pages
    and finds the same finished books in them; each book's number, length
    and section lengths are the feed's, its title is the feed's without
    the marks at its end (and perhaps with the article its page's address
    shows), every person kept carries a number the feed gives there and
    appears once, and a Gutenberg number or archive item is part of the
    address it was read from.
- **LibriVox manifests** (`parseLibrivoxManifest` in
  `librivox-records.ts`). It reads `librivox/manifest.json`, which an
  operator publishes from `scripts/pack-librivox.ts`.
  - Test and corpus: `librivox-manifest.fuzz.test.ts`,
    `corpus/librivox_manifest/`.
  - Oracle: an independent validator (version 1, a generation of
    lowercase letters, digits and dashes, and files named
    `ppp-fff.parquet` under the generation's folder with non-falling
    first keys and positive sizes) accepts exactly the same documents and
    yields the same files.
- **Podcast Index export rows** (`parseExportRow` in `podcast-export.ts`).
  It reads each row of the weekly export, whose every text was typed by
  whoever publishes the feed, for `scripts/import-podcasts.ts`.
  - Test and corpus: `podcast-export.fuzz.test.ts`,
    `corpus/podcast_export/`.
  - Oracle: a separate check of the row lists exactly the same shows; the
    numbers and addresses kept are the row's own; no address with a name or
    password, a parameter named like a key, a `private` folder or a
    member-feed host is kept; texts hold no control character or half a
    surrogate pair, and every record made from the show fits the record
    limit.
- **Podcast manifests and state files** (`parsePodcastManifest` and
  `parseState` in `podcast-files.ts`). They read
  `podcasts/manifest.json` and the state file it names, which an operator
  publishes from `scripts/import-podcasts.ts`.
  - Test and corpus: `podcast-manifest.fuzz.test.ts`,
    `corpus/podcast_manifest/`, `corpus/podcast_state/`.
  - Oracle: independent validators, which take the keys and lines apart by
    hand, accept exactly the same documents (rising shards, first keys in
    their shard, no file both live and waiting to be deleted); what is
    accepted writes back to the same manifest and the same state text.
- **Podcast feeds** (`readXml` in `xml.ts`, `parseFeed` in
  `podcast-feed.ts`, and `showTags` and `episodeTags` in
  `podcast-tags.ts`). They read the feeds of the listed shows, which
  anyone can write, for the hourly checks and `scripts/seed-feeds.ts`.
  The private feed lookup uses the same parser on a bounded RSS prefix.
  Only complete entries qualify for the public episode menu. Tests hold
  ingestion open while reading results and exercise stale selections.
  `podcast-artwork.test.ts` checks the feed address, redirects, image host
  and path rules and episode IDs with `corpus/podcast_feed/artwork.xml`.
  `podcast-reads.fuzz.test.ts` covers the public feed field in
  `corpus/podcast_details/feed.json`. The RSS.com and Podigee seeds
  also exercise artwork paths and publisher links. The Apple episode
  seed checks exact show and track numbers in directory links.
  - Test and corpus: `podcast-feed.fuzz.test.ts`, `corpus/podcast_feed/`.
  - Oracle: feeds that a separate writer makes from known episodes and
    Podcasting 2.0 tags, with links to a hub and to themselves, in random
    order and with random escaping, read back
    as those. For
    any document every element that opens closes, episodes are unique,
    dated ones come newest first, texts are well formed and within their
    limits, lists hold no more than theirs and nothing twice, every address
    kept is an open web address, and the wait planned
    from it is between an hour and 30 days. Documents of 200,000 repeated
    markers are read within the test's time limit.
- **Podcast episode files and requests** (`parseShowEpisodes` and
  `parseEpisodesRequest` in `show-episodes.ts`). They read a show's file
  back from the bucket and the body of `POST /catalog/v1/podcasts/episodes`.
  - Test and corpus: `show-episodes.fuzz.test.ts`,
    `corpus/show_episodes/`, `corpus/episodes_request/`.
  - Oracle: checks that take both apart by hand accept the same requests and
    no file with a repeated or missing id; an accepted file writes back to
    the same. After random rounds of changes a file holds what a plain map of
    the episodes holds, newest first.
- **Book display metadata** (`bookDisplay` in `book-display.ts`). This
  projection groups equivalent series names and maps genre labels for readers.
  - `book-display.fuzz.test.ts` replays `corpus/book_display/` and tests
    position retention, vocabulary labels and duplicate and parent suppression.
    Comma-bearing namespaced values are checked separately from combined
    store genres and ordinary lists.
- **Podcast display pages** (`episodeSpan`, `validSelection` and `podcastCover` in
  `podcast-reads.ts`). They validate a shard entry or the range of one
  compressed show, and the show number and optional episode or page cursor
  from a service binding. The show can carry a static cover URL.
  - Test and corpus: `podcast-reads.fuzz.test.ts`, `corpus/podcast_details/`.
  - Oracle: independent arithmetic checks bound the offset, file size and
    read length. A character scan checks each digest and episode id. At most
    one complete selection is accepted per show. For mutations of
    `cover.json` and `twit.json`, a URL parser checks the HTTPS origin, bare path and
    image suffix. Query parameters and fragments never survive.
- **Announcements of changed feeds** (`parseHead`, `parsePodpings`,
  `parseChangeHead` and `parseSignals` in `podcast-signals.ts`, and
  `parseChangedRequest` in `feed-parts.ts`). They read a Hive node's
  replies, in which anyone can write a notice, the start of Podcast Index's
  change files, the announcements a run keeps, and a library's request for
  changed shows.
  - Test and corpus: `podcast-signals.fuzz.test.ts`,
    `corpus/podcast_signals/`.
  - Oracle: a separate walk over the reply's operations finds the same
    feeds; a change file read whole names the same feeds as its start, and
    every start of a file gives either nothing or that answer; the file
    before it is always on Podcast Index's own host; an accepted request
    holds one number and nothing else.
- **Requests for similar podcasts** (`parseSimilarRequest` in
  `podcast-similar.ts`). It reads the body of
  `POST /catalog/v1/podcasts/similar`.
  - Test and corpus: `similar-request.fuzz.test.ts`,
    `corpus/similar_request/`.
  - Oracle: a check that takes the body's names and values apart by itself
    accepts the same requests, with the same show and limit.
- **Podcast hubs** (`headerLinks`, `parseHubCall`, `readNotice` and
  `parsePush` in `podcast-hubs.ts`). They read the `Link` header of a
  feed's answer, which anyone can write, and the calls to
  `/catalog/v1/podcasts/notices/`, which anyone can make.
  - Test and corpus: `podcast-hubs.fuzz.test.ts`, `corpus/hub_link/`,
    `corpus/hub_call/`; `feed-state.fuzz.test.ts` for what is remembered of
    a hub.
  - Oracle: a reader that goes through a header one character at a time finds
    the same links in every well-formed one; the first value of each name,
    decoded by hand, decides which calls are accepted, and a challenge that
    is sent back holds no character that could be markup; no changed address
    is taken for one the catalog made.
- **Podcast feed state and feed lists** (`parseFeedState` and
  `parseFeedList` in `feed-state.ts`). They read back what the last check
  left and the addresses `scripts/import-podcasts.ts` published.
  - Test and corpus: `feed-state.fuzz.test.ts`, `corpus/feed_state/`.
  - Oracle: an independent validator accepts exactly the same state files;
    what is accepted writes back to the same state and the same list. Over
    random edits of a feed, `compareFeed` finds from its hashes what a
    comparison of the whole lists finds.
- **The cleanup's notes** (`parseUnused` in `cleanup.ts`). It reads
  `maintenance/cleanup.json`, which decides when an unused folder of the
  bucket may be deleted.
  - Test and corpus: `cleanup.fuzz.test.ts`, `corpus/cleanup/`.
  - Oracle: an independent validator (version 1, at most 1,000 folders,
    each once, each `<set>/<generation>` of a set the cleanup covers, with
    whole seconds that are not negative) accepts exactly the same
    documents and yields the same times, so a note never names a folder
    of what libraries contributed.
- **Wikipedia article replies** (`parseArticleReply`, `plotSection` and
  `parsePlotFact` in `wikipedia-plot.ts`). They read the action API
  replies `scripts/fetch-plots.ts` gets for each book's English
  Wikipedia article in the Wikidata import job, and the plots it writes
  for `scripts/pack-wikidata.ts`.
  - Test and corpus: `wikipedia-plot.fuzz.test.ts`, `corpus/wikipedia_plot/`.
  - Oracle: a separate reading of the JSON finds an error for a reply
    that is not a JSON object or carries another API error, a retry
    exactly when the error code is `maxlag` or `ratelimited`, and the same
    first page with
    a usable title, text and positive whole revision; every plot kept
    holds 200 characters to 24,000 bytes, no control characters but line
    breaks, no heading line, no run of blank lines and only lines of the
    article, and reads back unchanged through `parsePlotFact`.
- **Wikidata facts manifests** (`parseFactManifest` in
  `wikidata-facts.ts`). It reads `wikidata/manifest.json`, which the
  Wikidata import job writes from a Container outside the Worker.
  - Test and corpus: `wikidata-manifest.fuzz.test.ts`,
    `corpus/wikidata_manifest/`.
  - Oracle: an independent validator (version 1, a generation of
    lowercase letters, digits and dashes, at most 100,000 files named
    `ppp-fff.parquet` under `wikidata/<generation>/` with first keys of at
    most 64 characters that do not fall in UTF-8 byte order, and positive
    sizes, and one or two such generations joined with a plus sign as
    `joined`) accepts exactly the same documents and yields the same files.
- **Manifests of the kept Wikidata entities** (`parseEntityManifest` in
  `entity-files.ts`). It reads `entities/manifest.json`, which the same job
  writes and later jobs and the Worker read.
  - Test and corpus: `entity-manifest.fuzz.test.ts`,
    `corpus/entity_manifest/`.
  - Oracle: the list of files rebuilt from how many each of the four outputs
    has must be the document's, with whole sizes from 1 byte to 32 MiB; it
    accepts exactly the same documents.
- **Wikidata facts entries** (`factAnswers` in `wikidata-facts.ts`). It
  reads each entry's key, kind and facts JSON from the facts files the
  Wikidata import job writes.
  - Test and corpus: `wikidata-facts.fuzz.test.ts`,
    `corpus/wikidata_facts/` (each seed a JSON array of entries).
  - Oracle: an independent check (a 32-digit lowercase hex key, kind 1, 2
    or 3, and a JSON object with a string `qid`) keeps exactly the same
    entries with the same key, type and facts; `factAnswers` never throws.
- **Wikidata import job statuses** (`parseJobStatus` in
  `wikidata-job-protocol.ts`). The `WikidataImport` object reads each
  `/status` reply of the job, which runs over untrusted dump bytes in its
  Container; the manifests it then reads go through `parseFactManifest` and
  `parseEntityManifest`, fuzzed above. The `LibrivoxImport` object reads its
  job the same way, with `parseLibrivoxManifest`.
  - Test and corpus: `wikidata-job-status.fuzz.test.ts`,
    `corpus/wikidata_job_status/`.
  - Oracle: an independent check (state `idle`, or `running` / `done` /
    `failed` with a generation of lowercase letters, digits and dashes,
    and a string error for `failed`, cut to 2,000 characters) accepts
    exactly the same replies with the same values.
- **Catalog file requests** (`catalogFileKey` in `catalog-outbound.ts`).
  The same job asks the Worker for the catalog's files over a host only its
  Container can reach. What it asks for decides which bucket object it
  gets.
  - Test and corpus: `catalog-file.fuzz.test.ts`, `corpus/catalog_file/`.
  - Oracle: an independent reading of the URL (the exact host, then
    `manifest.json` or a folder, a generation and a file name of the index,
    the records or the kept Wikidata entities) gives exactly the same key, and none for any other
    text or method.
- **Podcast Index import inputs** (`exportDay`, `parsePodcastStart` and
  `isPodcastOutput` in `podcast-job.ts`, `podcastFileKey` in
  `catalog-outbound.ts`). They read the date Podcast Index's server gives its
  export, the start the import's Container is posted and what that Container
  asks the Worker for. The manifest it makes goes through
  `parsePodcastManifest`, fuzzed above.
  - Test and corpus: `podcast-job.fuzz.test.ts`, `corpus/export_date/`,
    `corpus/podcast_start/`, `corpus/podcast_catalog_file/`.
  - Oracle: a calendar counted by hand accepts exactly the same dates, their
    weekday included, and the same starts; a reading of the URL by its parts
    gives exactly the same key.
- **Apple Podcasts numbers** (`parseAppleRequest` and `parseAppleNumbers` in
  `apple-claim.ts`). They read the pairs of number and feed address that a
  library posts, and the vested ones the weekly import gets from the Worker.
  - Test and corpus: `apple-claim.fuzz.test.ts`, `corpus/apple_request/`,
    `corpus/apple_numbers/`.
  - Oracle: an independent reading refuses the same shows, each in its place,
    and spells the feeds of the others the same; the import's text is taken
    apart line by line and holds the same numbers. Every accepted pair
    survives that text.
- **Episodes' transcripts** (`readTranscript`, `passagesOf`, `transcriptPassages` in
  `transcript.ts`). A feed names their address and type, and anyone can write
  both. They are WebVTT, SubRip, JSON, HTML or plain text, told apart by their
  content.
  - Test and corpus: `transcript.fuzz.test.ts`, `corpus/transcript/`.
  - Oracle: known speech, written in each format apart from the reader, comes
    back word for word. For any file, what is read has no control characters
    and keeps its limits, and the passages follow each other and leave
    nothing out. Generated cues predict the exact start of the first line
    of each passage. Any offsets recovered from mutations stay in range
    and in order.
- **Podcast passage releases** (`parseMomentManifest`, `readMoment` in
  `moment-search.ts`). A release names the episode sets and the files
  recording approved vectors and optional cue starts.
  - Test and corpus: `moment-search.fuzz.test.ts`,
    `corpus/moment_manifest/` and `corpus/moment_row/`.
  - Oracle: independent character and count checks recognize the same
    manifest and live generations. Integer arithmetic over single bytes
    recovers the same key, position and cosine or rejects the same row.
    Large synthetic groups exercise the byte and request bounds.
- **The embedding Container's answers** (`embedAnswer` in `embed-answer.ts`).
  They are the vectors of texts from feeds anyone can write.
  - Test and corpus: `embed-answer.fuzz.test.ts`, `corpus/embed_answer/`.
  - Oracle: numbers put together from their bits, apart from the reader, are
    the same, and an answer is taken exactly when all of them are there and
    finite.
- **Podcast search files** (`parseEpisodeSets` and `GoneKeys` in
  `episode-sets.ts`, `parseEpisodeStart`, `parseMade` and `isEpisodeOutput` in
  `episode-job.ts`, and `foundKey` in
  `catalog-outbound.ts`). They read the manifest of the episodes' search
  sets, the start the daily build's Container is posted and the sets it
  reports, the keys a set takes
  from older ones, and what that Container asks the Worker for: rows, the
  sets' manifest, what a set says of its shows (`about`), its removals
  (`gone`) and its episode rows (`works`) for offline similarity. The search
  files themselves are read by the code fuzzed above.
  - Test and corpus: `episode-sets.fuzz.test.ts`, `corpus/episode_sets/`,
    `corpus/episode_sets_v1/`, `corpus/episode_start/`, `corpus/episode_made/`,
    `corpus/episode_catalog_file/`, `corpus/late_transcripts/`.
  - Oracle: a check field by field accepts exactly the same manifests, whose
    files add up to the sizes they state, the same names to rebuild from a
    version 1 inventory, and the same starts and results of
    the sets a day may build. A reading of the URL by its parts checks the
    optional 64-digit hex digest on a transcript batch and gives exactly
    the same key. A list of gone keys holds exactly what a
    plain set of them holds. A separate calendar check confirms that only
    markers for a closed source month and a missed build day can trigger
    a catch-up. Only a newer published set retires a marker.
- **Catalog file requests** (`catalogFileKey` in `catalog-outbound.ts`).
  The same job asks the Worker for the catalog's files over a host only its
  Container can reach. What it asks for decides which bucket object it
  gets.
  - Test and corpus: `catalog-file.fuzz.test.ts`, `corpus/catalog_file/`.
  - Oracle: an independent reading of the URL (the exact host, then
    `manifest.json` or a folder, a generation and a file name of the index,
    the records or the kept Wikidata entities) gives exactly the same key, and none for any other
    text or method.
- **Range responses** (`contentRangeStart` in `bucket.ts`). It reads the
  `Content-Range` header of each range of the dump the import fetches, and
  of each range read from the B2 bucket.
  - Test and corpus: `content-range.fuzz.test.ts`, `corpus/content_range/`.
  - Oracle: an independent reading of `bytes A-B/N` accepts exactly the
    same headers and yields the same first byte.
- **B2 replies** (`parseSession`, `parseFileNames`, `parseVersions`,
  `parseUploadTarget` and `parseErrorReply` in `b2-replies.ts`). They decide
  what of B2's sign-in, listing, version, upload-URL and error replies the
  bucket client trusts, including the hosts its tokens are sent to and the
  error code that decides whether it signs in again.
  - Test and corpus: `b2-replies.fuzz.test.ts`, `corpus/b2_replies/` (each
    seed named for its reply: `session-*`, `names-*`, `versions-*`,
    `upload-*`, `error-*`).
  - Oracle: an independent reading (hosts through URL parsing, one label
    under `backblazeb2.com`, or `backblaze.com` for upload pods, written as
    parsed; error codes of 1 to 64 lowercase letters or underscores)
    accepts exactly the same replies and yields the same session, names,
    versions, target and error; pages over 1,000 entries are refused.

### Member dashboard

The member dashboard's readers of untrusted text share one test,
`tools/diagnostics-collector/dashboard-input.fuzz.test.ts`. Each reader
below names the corpus it replays, under `tools/diagnostics-collector/`,
and the oracle its results are checked against.

In `dashboard/report-ids.ts`, `dashboard/signature.ts`,
`dashboard/pages.ts` and `dashboard/session.ts`:

- **Report IDs parser** (`parseIssueReportIds`) decides which reports an
  issue claims. Corpus `corpus/report_ids/`. Oracle: IDs re-derived by a
  separate walk, all UUIDs present in the body, capped.
- **Stored-report summary** (`summarizeReport`) writes every report's index
  row. Corpus `corpus/signature/`. Oracle: level counts recounted, a
  signature exactly when an error or warning exists, bounded control-free
  fields, the slowest `latency_ms` recomputed, an install key only when the
  stored one is 64 lowercase hex characters, a route only with a
  signature, every error and warning counted once as a tripping event or as
  context, and a burst named by events of its trigger's own kind.
- **Event log** (`eventLog`) renders a report page's stored events. Corpus
  `corpus/signature/` (shared with the signature reader). Oracle: one row
  per event up to 1000, level counts that add up to the rows, no event text
  left as markup, and no throw.
- **Session check** (`sessionToken` and `memberFromRow`) decides whether a
  request is signed in, and as whom. Corpus `corpus/session/`. Oracle: a
  session token found exactly when a separate cookie walk finds a
  well-formed one; a member only for a live row with a valid id and login;
  admin only when the row says so.

In `dashboard/auth.ts`:

- **Sign-in callback check** (`parseCallback`) decides, from the callback
  query and cookies, whether a code is traded with GitHub, which page
  the member lands on, and how many times the busy page has retried.
  Corpus `corpus/oauth_callback/`. Oracle: accepted
  exactly when a separate cookie walk finds a state that matches the query
  and a well-formed code and verifier. It returns those values, a
  return page that the URL parser resolves on the same origin to a
  dashboard page, and a `retry` count that is the query's plain integer
  when it is 1 to 5 and 0 otherwise.
- **Return-page check** (`safeNext`) turns a `next` query parameter or
  cookie part into a redirect target. Corpus `corpus/next_path/`. Oracle: a
  return page kept only when it is such a page, and never refused when it
  is one.

In `dashboard/github.ts`:

- **Membership decision** (`membershipDecision`) decides, from GitHub's
  membership answer, whether sign-in grants member or owner access. Corpus
  `corpus/membership/`. Oracle: granted only for an active membership with
  the same user id, or a 404 for the owner itself; admin only when GitHub
  says so; an error for any other failed status.
- **Repository role decision** (`repoRoleDecision`) decides, from GitHub's
  repository permission answer, whether a member may list and download
  [sealed CI reports](#fuzz-crash-triage). Corpus `corpus/repo_role/`.
  Oracle: allowed only when the answer's `user.id` is the member's and its
  `role_name` is `admin` or `maintain` (never from `permission`, which a
  custom role can set to `admin`); refused for a 404; an error for any
  other failed status.
- **Pull request decoder** (`decodePullRequests`) decides, from GitHub's
  GraphQL answer, whether the sync drops an issue or replaces its pull
  request links, and which issue takes the reports of one closed as a
  duplicate. Corpus `corpus/pull_requests/`. Oracle: decoded to exactly
  the well-formed pull requests in this repository; the label check fails
  only on a complete label list without `diagnostics`; the duplicated issue
  only from GitHub's link or the closer's own comment; an error for GraphQL
  errors or a missing repository.
- **Issue listing decoder** (`decodeIssuePage`) moves the sync cursor and
  feeds `storeIssue`. Corpus `corpus/issue_page/`. Oracle: decoded to the
  numbered non-PR entries with string fields, full by raw count, with the
  newest parseable update.
- **Sign-in and token decoders** (`decodeInstallationId`,
  `decodeInstallationToken`, `decodeAccessToken`, `oauthErrorCode`,
  `decodeUser`, `retryAfterSeconds`). Corpus `corpus/github_auth/`. Oracle:
  tokens, ids and users accepted only when well-formed; an OAuth error code
  kept only when it is a short lowercase identifier; a `Retry-After` wait
  only when it is 1 to 6 digits, at most a day.
- **Issue notice** (`parseIssueNotify`) and **single-issue decoder**
  (`decodeIssue`), from the ingest Action, decide which issue is re-read
  and whether it stays linked. Corpora `corpus/issue_notify/` and
  `corpus/issue/`. Oracle: a notice accepted only as an object whose
  `issue` is an integer from 1 to 10^9; a single issue decoded only when it
  is a numbered non-PR issue, labeled exactly when a label is
  `diagnostics`.
- **Summary receipt** (`parseSummaryDone`), from the ingest Action, decides
  which issue stops being handed out for a summary comment. Corpus
  `corpus/summary_done/`. Oracle: a separate walk over the parsed value,
  with the fingerprint checked character by character.
- **Attach body** (`parseAttachRequest`), from the ingest Action, decides
  which reports the ledger links to which open issues as triage's. Corpus
  `corpus/triage_attach/`. Oracle: accepted only as a `links` list of at
  most twenty objects, each a distinct issue number from 1 to 10^9 with a
  non-empty list of report UUIDs or collector object names, lowercased. A
  report is kept under the first issue naming it, at most five hundred in
  all, re-derived by a separate walk.
- **Issue comments decoder** (`decodeComments`) names the comment the
  owner's "Update GitHub now" button edits in place, or decides that one is
  posted. Corpus `corpus/issue_comments/`. Oracle: a hand walk of the
  first hundred entries that takes the first with a positive safe integer
  `id`, a `user` whose `type` is exactly `Bot`, and a `body` that begins
  with the marker.
- **Locked-issue reader** (`isLockedMessage`) decides whether GitHub's
  refusal of that write is final. Corpus `corpus/locked_message/`.
  Oracle: true only for an object whose `message` is a string of at most
  1000 characters containing "issue is locked" in any ASCII letter case,
  single-spaced, with no word character touching either end.

The same test also checks the release and fix-tracking readers against
these oracles:

- a merge commit kept only for a merged pull request with a 40-character
  lowercase hex oid;
- a `fixed-in:<version>` label read only as a well-formed
  `MAJOR.MINOR.PATCH`, with optional prerelease and build;
- label names for the close button read only from objects with a string
  `name` of at most 100 characters;
- releases decoded to the published non-draft entries with a plain tag
  name, oldest first;
- a compare answer read as containing only for `identical` or `behind`,
  and as not containing only for `ahead` or `diverged`;
- a default branch kept only when it is a plain git branch name, by rules
  written out one by one.

In `dashboard/links.ts` and `dashboard/storage.ts`:

- **Ledger correction form** (`parseLinkAction`) decides which report a
  member attaches to, detaches from or moves between which issues, and
  which issue is merged into which. Corpus `corpus/link_action/`. Oracle:
  accepted exactly when a separate walk over its pairs finds a known
  action, an issue number, a lowercase UUID where the action needs a
  report, and a different issue number where it needs a target.
- **B2 listing decoder** (`decodeListPage`) names the objects report
  viewing downloads, and where reindexing continues. Corpus
  `corpus/b2_list/`. Oracle: decoded to exactly the uploaded entries with a
  string name and id, without throwing.

In `dashboard/triage-forms.ts`, tested in
`tools/diagnostics-collector/triage-forms.fuzz.test.ts` against a form
body split and percent-decoded by hand:

- **Triage mark form** (`parseTriageMark`) decides which reports a member
  marks seen or noise, or puts back in the queue. Corpus
  `corpus/triage_form/`. Oracle: a known state and one to 40 distinct
  lowercase UUIDs.
- **Mute form** (`parseMuteAction`) decides which signature leaves the
  triage queue and the ingest pull, why, and until when. Corpus
  `corpus/mute_form/`. Oracle: a 16-hex signature, and for a mute a
  trimmed, control-free reason of 1 to 200 characters and exactly one end
  (1 to 365 days, or a release version).
- **Owner close form** (`parseCloseAction`) decides which issue an owner
  closes on GitHub and the fixed-in label it gets. Corpus
  `corpus/close_form/`. Oracle: an issue number, and a release version
  when closing as fixed.

### Diagnostics MCP server

The [MCP server](../adr/diagnostics-mcp.md) on the diagnostics collector
lets an agent a member approved read reports. Its readers of untrusted
input live in `tools/diagnostics-collector/`; the token, client metadata
and redirect URI checks belong to `@cloudflare/workers-oauth-provider`.

- **MCP request** (`parseMcpRequest` in `mcp-protocol.ts`). It decides
  what an agent's `POST /mcp` runs: the HTTP checks, then one JSON-RPC
  message in either the 2026-07-28 or the handshake-era protocol.
  - Test and corpus: `mcp-protocol.fuzz.test.ts`, `corpus/mcp_request/`
    (each seed holds the method, headers and body).
  - Oracle: the transport rules written out again as a sequence of
    checks, compared on kind, HTTP status, JSON-RPC code and id; every
    error message comes from a fixed list, so request text is never
    echoed.
- **Tool arguments** (`parseToolArgs` in `mcp-tools.ts`). It decides the
  arguments a tool runs with.
  - Test and corpus: `mcp-protocol.fuzz.test.ts`, `corpus/tool_args/`.
  - Oracle: a small JSON Schema validator over each tool's published
    `inputSchema`: arguments are accepted exactly when the schema allows
    them, and a refusal never repeats an argument.
- **Reply sanitizer** (`sanitizeText` and `sanitizeValue` in
  `mcp-reply.ts`). It cleans every submitted string an agent reads.
  - Test and corpus: `mcp-reply.fuzz.test.ts`, `corpus/mcp_reply/`.
  - Oracle: properties checked with Unicode property escapes and the URL
    parser instead of the module's expressions. The output holds no
    control or format character, variation selector, tag character, lone
    surrogate or CR; every `://` left in it is a defanged `hxxp(s)` link or
    one the URL parser sends to the project's site or repository; values
    stay within the size and depth caps; and no key reaches a prototype.
- **Consent and revoke forms** (`parseConsentForm`, `parseRevokeForm` and
  `formActionSources` in `mcp-oauth.ts`). They decide whether a member
  approves an agent, with or without sealed report access, which approval
  Connected agents revokes, and the consent page's CSP `form-action`.
  - Test and corpora: `mcp-forms.fuzz.test.ts`, `corpus/consent_form/`,
    `corpus/revoke_form/`, `corpus/redirect_uri/`.
  - Oracle: forms decoded by the test's own reader, each key allowed once;
    a 43-character base64url handle, `approve` or `deny`, and `sealed` only
    as `on`; a 32-character lowercase hex approval id. A `form-action` source is
    `'self'` and at most one scheme-host-port origin or scheme with no
    character that could start another directive, and never `javascript:`,
    `data:`, `vbscript:`, `blob:` or `file:`.
- **Injection screen** (`parseScreenAnswer` and `screenText` in
  `mcp-screen.ts`). They choose the report text the Workers AI screen
  reads and read its answer, which that text can steer, to decide whether
  agents see `collector.injection_warning`.
  - Test and corpora: `mcp-screen.fuzz.test.ts`, `corpus/screen_answer/`,
    `corpus/screen_text/`.
  - Oracle: the answer's shape walked by hand and its first characters
    compared without the module's expression (YES warns, NO doesn't,
    anything else is unchecked); the screened text is a prefix of the
    distinct kind, outcome, plugin and operation strings of a well-formed
    telemetry section, then every message and field value, joined in
    full, cut at the limit, and the total counts all of it.
- **Sealed archive reader** (`TarScanner` in `tar-reader.ts`). It lists a
  decrypted sealed CI archive at upload, streaming, within member, header
  and size caps, and hands each member's data to the index.
  - Test and corpus: `tar-reader.fuzz.test.ts` (Node project),
    `corpus/sealed_tar/`.
  - Oracle: Python's `tarfile`
    (`scripts/tests/tar_listing_oracle.py`). Whenever the reader accepts an
    archive, `tarfile` accepts it too and lists the same names, types,
    sizes, link targets and data offsets; chunk boundaries never change the
    answer, and windows and the data handed on match the bytes written.
- **Sealed archive index** (`buildIndex` and `readUnpacked` in
  `sealed-index.ts`). It turns an uploaded `.tar.gz` into encrypted chunks
  and a member list, and serves every `get_sealed_file` window from them.
  - Test: `sealed-index.fuzz.test.ts`, over archives the test writes by
    hand from random files, and mutated gzip streams.
  - Oracle: the files themselves. Each member's offset, size and SHA-256
    match where the hand-written archive put the file, and every random
    window, across chunk edges, equals the file's bytes. Mutated streams
    are indexed or refused, never thrown on; tampered chunks, another
    report's chunks and short reads don't decrypt.

### Sign-in relay Worker

The tests and corpora live in `tools/link/` (see the
[sign-in relay ADR](../adr/sign-in-relay.md)). The client address runs in
`client-network.fuzz.test.ts`, the others in `requests.fuzz.test.ts`.

- **Registration** (`parseRegistration` in `requests.ts`). It reads a
  library's `POST /v1/sessions` body.
  - Corpus: `corpus/registration/`.
  - Oracle: an independent reading of the JSON. A body is accepted exactly
    when it has only the known keys, a known provider, a 43-character
    challenge, distinct scopes from the provider's list and a 97-byte
    uncompressed P-384 point.
- **Finish code** (`parsePickupRequest` in `requests.ts`). It reads the
  code a library presents to `POST /v1/sessions/<id>/pickup`.
  - Corpus: `corpus/pickup/`.
  - Oracle: an independent reading of the JSON. A body is accepted exactly
    when it is short enough and its only key is a code of eight letters of
    the code alphabet.
- **Callback** (`parseCallback` in `requests.ts`). It reads the query the
  provider sends to `/v1/hardcover`.
  - Corpus: `corpus/callback/`.
  - Oracle: a form decoder written for the test. A query is accepted
    exactly when no key repeats, the state is a session id, and it is
    either a success with exactly `code`, `state` and `iss` or an error
    with only the error fields, every value printable ASCII.
- **Client address** (`clientNetwork` in `client-network.ts`). It turns
  `CF-Connecting-IP` into the network the rate limits count.
  - Corpus: `corpus/client_address/`.
  - Oracle: an address reader that expands IPv6 to one 128-bit number. The
    key is the IPv4 address, the first 64 bits of an IPv6 address, or
    `unknown`; random hosts of one `/64` share a key and a neighboring
    `/64` never does.

### Discord bot Worker

The tests and corpora live in `tools/discord/` (see the
[Discord bot ADR](../adr/discord-bot.md)). The tests run in
`parsers.fuzz.test.ts` unless the entry names a separate file.

- **Registration** (`parseRegistration` in `library-key.ts`). It reads a
  library's `POST /v1/libraries` body.
  - Corpus: `corpus/registration/`.
  - Oracle: an independent reading of the JSON. A body is accepted exactly
    when it holds only a printable one-line name and a canonical 32-byte
    hash.
- **Library sign-in** (`parseCredential` in `library-key.ts`). It reads the
  `Authorization` header.
  - Corpus: `corpus/credential/`.
  - Oracle: fixed offsets into the text, with base64url checked by counting
    bits.
- **Discord preview gate** (`replayCase` in `preview.ts`). Only the named
  synthetic interactions are reachable with a valid, unexpired run key.
  - Corpus: `corpus/replay_gate/`.
  - Oracle: compare the method, path and credential directly and check
    the expiry by its individual digits and the clock.
- **Discord's signature** (`isFromDiscord` in `signature.ts`). It decides
  from two headers and the raw body whether Discord sent a request.
  - Corpus: `corpus/signature/`. A seed's name says whether it is accepted.
  - Oracle: signing the same timestamp and body again. A request is accepted
    exactly when the timestamp is 1 to 12 digits within five minutes of now
    and the signature is the one that signing gives.
- **Interaction** (`parseInteraction` in `interactions.ts` and `sourceOf` in
  `discovery-source.ts`). They read a body Discord signed, including the
  book and series commands and forms, optional private lookups, library
  scope, recommendation query, show or episode choice, series paging,
  private pricing and episode buttons and the club nomination form. Apple episode keys
  are accepted only in a show menu. A component interaction can carry the message
  that offered those controls.
  - Corpus: `corpus/interaction/`. `book_check.json`, `library_check.json`
    and `price_check.json` distinguish a compact pricing action from
    full detail selection across all three identifiers. `wish_button.json`
    requires a button carrying exactly one opaque wishlist selection.
    `series_menu.json` covers selection of
    the final work from a full 25-book series menu. `series_page.json`
    checks the separate five-book offsets for a private continuation.
    `book_private.json`, `podcasts_private.json` and `recommend_private.json`
    exercise boolean options. `linked_price.json` checks the public title key.
  - Oracle: an independent reading that says who did what and where, with
    the permission bits taken by division. Check the form fields, selected
    IDs and page offsets. Reconstruct the source application's public menu
    and nomination control separately. Read the source layout flag independently
    to distinguish a new private response from a podcast page update.
- **Poll votes** (`parseTally` in `discord.ts`). It reads the message of a
  club's poll.
  - Corpus: `corpus/tally/`.
  - Oracle: an independent reading. Votes are counted only for a poll whose
    answers are exactly the ones that were posted.
- **Catalog books** (`readBooks` in `catalog.ts`). It reads what the global
  catalog's Worker answers.
  - Corpus: `corpus/catalog/`.
  - Oracle: an independent choice of the entries with a work id and a title.
    Every kept text is one line without control characters.
- **Catalog results** (`readFound` and `readDetails` in `catalog.ts`). They
  read the ranked results and public metadata for a catalog query.
  - Corpus: `corpus/found/` and `corpus/details/`. `unspecified.json` checks
    that a search-only ISBN stays separate and disappears when the format is known.
    `display.json` covers the optional paired series and genre lists.
    Independently check both raw and preferred series names, positions and
    list lengths. `credits.json` checks complete names with embedded commas
    and the three-author limit. `ebook.json` checks alternate ebook ISBNs,
    including duplicates, bad check digits and a work with no ebook format.
  - Oracle: an independent choice of the entries with a work id, a title and
    a score from 0 to 1, in the same order. Every kept text is one bounded
    line.
- **Library message** (`parseFrame` in `frames.ts`). It reads what a
  library sends over its WebSocket.
  - Corpus: `corpus/frame/`. The `answer_discover.json` seed checks
    a private store and product link on an unheld match. The oracle
    checks route segments separately from a held book's single work id.
    `answer_radar.json` and `answer_held_radar.json` cover named interests
    on known matches. `answer_wishlist.json` and `answer_held_wishlist.json`
    check that only unheld works retain a wishlist selection.
  - Oracle: an independent reading of each message kind. Nothing the
    protocol doesn't name is kept.
- **Public podcasts** (`podcastResults` and `podcastPage` in `podcasts.ts`,
  `podcastThumbnail` in `podcast-cover.ts`). They render show and episode
  cards from the catalog binding.
  - Test and corpus: `podcasts.fuzz.test.ts`, `corpus/podcast/`.
  - Oracle: a URL parser reconstructs the exact allowed Apple Podcasts and
    Spotify episode addresses. A character scan checks the ids kept in the
    menu. Check the native card layout on search, show and episode
    replies. No feed or transcript reaches the reply. For mutations of
    `cover.json`, check the exact origin, directory segments and image
    extension of each accepted thumbnail, including TWiT album art. An extra path, query or
    fragment cannot reach Discord.
- **Apple Podcasts episodes** (`parseAppleEpisodes` in `apple-episodes.ts`).
  `apple-episodes.fuzz.test.ts` mutates `corpus/apple_episodes/` and checks
  that only distinct episodes from the requested public show survive. The
  test checks the field bounds and reconstructs each public episode link
  from numeric IDs. `entities.json` checks a single decoding pass over
  both titles and notes. Episode selection checks the GUID or a unique
  show, full title, publication time and duration match. Ambiguous and
  stale matches cannot produce a track button.
- **Public covers and offers** (`coverRedirect` and `parseOffer` in
  `public-media.ts`). They handle cover redirects and price replies from
  Apple Books. The retired Google response is a rejection case.
  - Test and corpus: `public-media.fuzz.test.ts`, `corpus/media/`.
  - Oracle: a URL parser reconstructs each Internet Archive hop for the
    requested cover. Independent field maps and whole-cent arithmetic
    check the edition, format, store link and US price for a single match.
- **Apple Books recording search** (`parseAppleWork` in `apple-work.ts`).
  `apple-work.fuzz.test.ts` mutates `corpus/apple_work/`. An independent
  check matches the full catalog title and byline against the responses.
  Only one US recording may match. The test verifies the USD price in
  whole cents and rebuilds the product link from the numeric ID, ignoring
  the provider's URL. Translations and ambiguous recordings are regression cases.
- **Libro.fm downloads** (`libro.ts`). `libro.fuzz.test.ts` mutates
  `corpus/libro/` and checks the exact ISBN, sale status, DRM declaration,
  price comparisons and reconstructed product destination.
- **Bookstore products** (`downpour.ts` and `thriftbooks.ts`). Only
  public edition identifiers may lead to direct store pages.
  - Tests and corpora include `downpour.fuzz.test.ts`, `corpus/downpour/`,
    `thriftbooks.fuzz.test.ts` and `corpus/thriftbooks/`.
  - Independent URL checks and offer selection verify the product and
    variant, ISBN match, availability and condition. ThriftBooks prices
    must be in whole US cents. The existing details corpus also covers
    bounded, deduplicated ISBN lists and their check digits.
- **Signed preview** (`replayCase` in `preview.ts`). It authorizes fixed
  synthetic scenarios on the temporary preview Worker.
  - Test and corpus: `preview.fuzz.test.ts`, `corpus/replay_gate/`.
  - Oracle: independent checks require a POST for a complete known path,
    the exact run credential and an unexpired deadline. Replay tests also
    restrict follow-up lookups to work ids from the preceding public reply.
    Check a single shared work, a series from a book title and a general
    recommendation query including the exact allowed second searches.
    The series probe permits only the first ranked work ID for the
    membership check, then that work and the series hits in one batch.
- **Shown text** (`plain` in `render-parts.ts`). It makes outside text safe
  in a Discord message.
  - Corpus: `corpus/text/`.
  - Oracle: a scan of the output that skips escaped characters. It finds no
    ASCII punctuation, line break, control or direction character.
- **Discord's replies** (`readOutcome` in `discord.ts`). It decides whether
  a channel is gone.
  - Corpus: `corpus/reply/`.
  - Oracle: the reply's `code`, read on its own. Only a 404 that names an
    unknown channel or server ends a pairing.
- **The application's record** (`parseApplication` in `scripts/setup.ts`).
  The deploy reads it to check that the bot's secrets belong together.
  - Corpus: `corpus/application/`.
  - Oracle: an independent reading of the JSON. It is accepted exactly when
    it holds an id of 17 to 20 digits and a public key of 64 hex digits.

- **Discord profile** (`bannerState` in `scripts/setup.ts`).
  `parsers.fuzz.test.ts` mutates `corpus/bot_profile/` and checks
  identity, the bot flag and the exact banner state. Only an explicit
  null for the verified bot permits an upload.

### Search-words Worker

`tools/search-words/` adds no parser of its own. The words people type go to
`Tokenizer::encode`, and the model's files to `PackManifest::parse`,
`RowIndex::parse` and `Tokenizer::from_bytes`, all covered by the
[`model_pack` and `sentencepiece_model`](#rust-boundaries) targets. Each file
is checked against a pinned SHA-256 before it is used.

### Website Worker

`tools/site/fuzz.test.ts` replays each corpus and runs seeded mutation
fuzzing in `npm test`.

- **`Accept-Encoding` parser** (`pickEncoding` in `tools/site/worker.ts`)
  picks the response's content coding. Corpus
  `tools/site/fuzz/accept_encoding/`. Oracle: RFC 9110 qvalues, `*` for
  unlisted codings, Brotli before gzip on a tie, nothing at `q=0`.
- **Page redirects** (`sitePageLocation` and `docsTarget` in
  `tools/site/worker.ts`) turn a request path into the page's one
  slash-free URL. Corpus `tools/site/fuzz/site_redirects/`. Oracle: the
  website moves exactly the slash and `.html` spellings of a listed page;
  a docs redirect stays under `/docs`, is slash-free, never repeats the
  request path and takes one hop, docs keys never leave the tree, and
  only a version's own `search-index.json` path names its search index.
  A `/docs/v/<name>/` path selects the listed version of that name, else a
  snapshot when the name is 7 to 40 lowercase hex digits, and nothing
  else; a snapshot's pages stay under its own prefix. The snapshot is
  served only at the one published commit its name starts
  (`publishedCommit`), checked against a plain prefix count. The render address
  the gateway builds for a page (`renderAddress`) reads back to the same
  path and format (`renderFormat`).
- **Code-block highlighter** (`highlight` in `tools/site/highlight.ts`)
  colors fenced code from the docs repository. Corpus
  `tools/site/fuzz/highlight/`, fuzzed across its languages. Oracle: an
  independent reader confirms the output is only escaped text and `hl-`
  spans, and gives back the input exactly.
- **Mermaid diagrams** (`diagram` and `cleanSvg` in
  `tools/site/diagram.ts`) draw ` ```mermaid ` fences from the docs
  repository as inline SVG. Corpus `tools/site/fuzz/diagram/`, fuzzed on
  both the diagram sources and the SVG that `cleanSvg` rebuilds. Oracle:
  an independent reader confirms the output is one `<svg>` of allowed
  elements, with no script or style attributes, no class but `mono`, no
  reference outside the diagram, and ids carrying the page's prefix.
- **Web API layout** (`layoutOperations` in
  `tools/site/api-reference.ts`, through `renderDoc`) rearranges the
  generated Web API pages from the docs repository into operation
  sections, with one panel per example response (`layoutResponses`),
  one per example request language (`layoutRequests`) and property rows
  for the parameter, body and response lists (`layoutProperties`).
  Corpus `tools/site/fuzz/api_reference/`. Oracle: the HTML nests
  properly, every section is labelled by its own heading with one badge
  for a known method, every response panel has a unique id and a caption
  marking its status, every request panel has a unique id naming its
  language and holds one code block, every property row has its head and
  every fold its summary and list, and the page keeps the same text as it
  has without the layout.
- **Web API index layout** (`layoutIndex` and `indexRoutes` in
  `tools/site/api-reference.ts`, through `renderDoc`) lays out the
  generated Web API index as route group cards with a quick-start
  aside, and reads its routes for the sidebar. Corpus
  `tools/site/fuzz/api_index/`. Oracle: the HTML nests properly, every card
  and aside is labelled by its own heading, every badge names a known
  method, and the page keeps the same text as it has without the layout.
- **Last-updated reader** (`pageDate` and `datedPages` in
  `tools/site/last-updated.ts`) dates each docs page from the docs
  repository's `last-updated.json`, and lists every page for
  `/sitemap.xml`. Corpus `tools/site/fuzz/last_updated/`. Oracle: the
  document's shape read through property descriptors, the date digit by
  digit against a days-in-month table, an optional `THH:MM:SSZ` time field
  by field, and each sitemap key segment by segment. The date shown is only
  `Mon D, YYYY`, and its `<time>` element holds only the date's own
  characters.
- **Generated manifest reader** (`parseGenerated` and the lookups built
  on it in `tools/site/generated.ts`) reads the docs repository's
  `generated.json`, which says which pages the docs build generated, from
  what, and which reference each belongs to; the Worker uses it for the
  Web API layout, the source line, the sidebar lists and the sitemap
  page. Corpus `tools/site/fuzz/generated/`. Oracle: the document read
  through property descriptors by exact types, every folder, page and
  source path segment by segment, each page under its folder, and the
  lookups (a page's reference, whether it is generated, its source, the
  Web API's pages and a reference's modules) derived plainly from the
  oracle's reading.
- **IndexNow sitemap reader** (`readSitemap` in `tools/site/indexnow.ts`)
  reads the live site's sitemaps in the `indexnow` workflow, which then
  submits the URLs they list. Corpus `tools/site/fuzz/indexnow_sitemap/`.
  Oracle: a hand-written scanner for the entries the Worker writes, its own
  entity decoder, a URL check against the site's origin and the
  last-updated date oracle.
- **IndexNow snapshot reader** (`readSnapshot` in `tools/site/indexnow.ts`)
  reads the previous run's snapshot back from its artifact. Corpus
  `tools/site/fuzz/indexnow_snapshot/`. Oracle: the document read through
  property descriptors, each URL checked against the site's origin and each
  date by the last-updated date oracle.
- **IndexNow snapshot artifact lookup** (`previousSnapshotRun` in
  `tools/site/indexnow.ts`) reads GitHub's artifact listing in the
  `indexnow` workflow and picks the run whose snapshot the next run
  downloads. Corpus `tools/site/fuzz/indexnow_artifacts/`. Oracle: an
  explicit walk of own properties: the first entry wins that is named
  `indexnow-snapshot`, has `expired` exactly `false`, was uploaded on the
  default branch and whose run `id` is a positive safe integer.

### Hosted demo Worker

`tools/demo/test/inputs.fuzz.test.ts` replays the corpora under
`tools/demo/corpus/` and runs seeded mutation fuzzing in `npm test`. The
inputs live in `tools/demo/src/routes.ts`, `src/inputs.ts`,
`src/sign-in-pages.ts`, `src/live.ts` and `src/alerts.ts`.

- **Client address** (`clientNetwork` in `src/client-network.ts`) picks the
  network the visitor limits count. Corpus `client_address/`, run by
  `test/client-network.fuzz.test.ts`. Oracle: the same as the
  [sign-in relay](#sign-in-relay-worker)'s.
- **Route check** (`classify`) decides whether a visitor's request may
  reach their container. Corpus `route/`. Oracle: a forwarded path decodes
  to clean segments and matches no refused operation, a write matches a
  listed one, and a sign-in start is always counted.
- **Visitor cookies** (`readSessionToken`, `cookiesForContainer`). Corpus
  `cookie/`. Oracle: the session cookie is found exactly when a separate
  walk finds a well-formed `__Host-demo`, and no `__Host-` or `__Secure-`
  cookie is forwarded.
- **Sign-in page routing** (`signInPageToken`, `loadsDocument`,
  `routedSession`). A store's sign-in page sends its requests without the
  demo's cookies, so its path's token picks the session, and the
  `Sec-Fetch-*` headers say whether a document may load. Corpora
  `sign_in_path/` and `sign_in_fetch/`. Oracle: a request is a page's part
  only with exactly one mode that parts use and no document destination; the token is
  exactly a separate walk's 32-lowercase-hex first segment after the
  mount, and over random request sequences (paths, cookies, times) a
  request without a cookie reaches only the session whose cookie request
  first opened that token's page, only for six minutes, and, when it may
  load a document, only with the page cookie that session was given; the store
  holds token hashes, never tokens.
- **Container `Set-Cookie` lines** (`rewriteSetCookie`,
  `portalSessionFrom`). Corpus `set_cookie/`. Oracle: a rewritten
  `Set-Cookie` keeps its name, has no `Domain`, ends in exactly one
  `Secure` and has no control characters. A portal session only when
  exactly one well-formed value is set.
- **Container JSON answers** (`decodeConnections`, `decodeClaimTicket`,
  `decodeOwnerId`, `decodeInstances`, `decodeDiscoverReady`). Corpora
  `connections/`, `claim_ticket/`, `owner_id/`, `plugin_instances/`,
  `discover_status/`. Oracle:
  connections deduplicated, bounded and well-formed; a claim ticket only
  when well-formed; the visitor's id only from the first user with its
  login and the Owner role, when that id is a positive safe integer; only wanted default plugin instances with well-formed
  ids, the first per plugin, on a well-formed node id, marked deployed
  only when that instance has a `present` row for that node; a shelves-ready flag
  only when `ready` is a boolean in an object.
- **Launch form** (`decodeLaunchForm`). Corpus `launch_form/`. Oracle: the
  token equals a separate form-urlencoded parse's first
  `cf-turnstile-response` when that is printable ASCII, and there is none
  from an oversized body or token.
- **Turnstile's verdict** (`siteverifyPassed`). Corpus `siteverify/`.
  Oracle: passed only for success on this host and action.
- **Live status socket** (`liveRequest`, `liveCommand`). Corpora
  `live_request/`, `live_message/`. Oracle: a socket only for a GET whose
  `Upgrade` is `websocket` in ASCII letters of either case, from this
  origin, with a session; a command only for exactly the text `sync`.
- **New-session alert inputs** (`acceptedLanguages`, `requestCountry`).
  The visitor's `Accept-Language` header and the request's `cf.country`
  choose what a Discord alert names. Corpora `accept_language/`,
  `cf_country/`. Oracle: a separate walk's tags (subtags of 1–8 letters,
  then letters or digits; at most 35 characters), with weights checked
  character by character, zero weights, `*` and repeats dropped, ordered
  by weight and cut to three; a country only when `country` is a string of
  an uppercase letter and an uppercase letter or digit.
- **Cloudflare API answers at deploy time** (`decodeApiResponse`,
  `findWidget`, `widgetKeys` in `scripts/worker-secrets.ts`). Corpus
  `cf_api/`. Oracle: `result` only on a 2xx with `success: true`, otherwise
  only its integer error codes. The demo widget only with a printable site
  key and printable, deduplicated, bounded hostnames, and keys only when
  both are printable.

### Storage guests

The `b2`, `r2` and `s3` guests read their store's replies, notification
bodies and (for `s3`) the AWS credentials the operator shares inside the
jailed isolate. What reaches the host is the storage
reply that `storage_reply` already covers, so these readers guard what the
guest stores, lists and reports. Each guest's `test/fuzz.test.ts` replays
its corpora under `fuzz/` and runs seeded mutation fuzzing, on the bytes
and on the parsed JSON tree (or the XML text), against independent
oracles, in `npm test` (the `workerd_guests` check). `FUZZ_SEED` and
`FUZZ_ITERATIONS` pick another run. The `r2` and `s3` guests bundle the
same S3 protocol modules from `packages/bucket-store` (`s3-xml`, `store`,
`sigv4`, `body`, `hash`), so the `r2` targets below cover both.

- **`b2_reply`**: byte 0 modulo 9 picks the reader: an authorization (0),
  a bucket list (1), an upload URL (2), one file version (3), a file-name
  page (4), a file-version page (5), an uploaded part (6), an error reply
  with bytes 1 and 2 as its status (7), or download headers, one
  `name: value` per line (8). Reading throws only its own reply error and answers the same
  twice. An error reply always reads, with a non-empty code, and code and
  message cut to 1,024 bytes without control characters. An accepted
  reply agrees with an independent walk of the same JSON (token, file
  names and ids, list lengths, part number); its URLs are plain `https`;
  every file name passes the oracle's own copy of B2's naming rules; a
  file-name page's continuation is past every listed name; a
  file-version page continues with a name and a file id together, so it
  may continue at the last listed name, and lists each name's versions
  newest first; every SHA-1 is 40 lowercase hex digits; an error code
  other than `unknown` is exactly the one the error object sent; and accepted download headers name a file id
  and a body no longer than the file. Percent-encoding any text matches
  the oracle's own encoder and decodes back to the text.
  Readers in `src/b2-api.ts`; corpus `fuzz/b2_reply/`.
- **`b2_event`**: byte 0 picks the boundary (even: one webhook body, with
  bit 1 picking the destination's key prefix, clear: none, set:
  `library/`; odd: a notification-rules reply). Parsing throws only its own parse error
  and answers the same twice; a body over 1 MiB is refused as too large. An
  accepted body agrees with an independent walk of the same JSON: the same
  keys in order, each a non-empty `changed` entry without listing fields,
  version or sequencer, and the same times; and a body that walk finds
  well formed is accepted. Events of other types (test events, live
  reads) or for another bucket, and names outside the prefix, are skipped
  before the name is checked. An accepted rules reply lists at most 100
  rules whose names match the walk, in order, are distinct and 1 to 63
  bytes, every signing secret it reports is 32 letters or digits, and
  sending back the rules that are not the destination's own keeps each one
  as listed without B2's computed fields.
  Readers in `src/b2-events.ts`; corpus `fuzz/b2_event/`.
- **`s3_reply`** (`r2`): byte 0 modulo 6 picks the reader: a
  `ListObjectsV2` page (0; bit 6 asks for at most 2 objects instead of
  1,000), an `InitiateMultipartUpload` reply (1), a multipart completion
  (2), a copy result (3), a part copy result (4) or an error document (5).
  The reader is a small XML tree walk that refuses a DOCTYPE, caps a reply
  at 4 MiB, 16 levels and 20,000 elements, and throws only its own reply
  error. A page lists no more objects than asked for, each with a
  non-empty key within 1,024 bytes and without control characters, a safe
  non-negative size, and a quoted-free ETag; its continuation token is
  non-empty, within 2,048 bytes and without control characters. An upload
  id is trimmed, non-empty and within 2,048 bytes; an error's code and
  message are trimmed, without control characters and cut to 200
  characters. Listings written from random models (with entities, numeric
  references, CDATA, comments, namespace prefixes and shuffled siblings)
  read back exactly. Readers in `src/s3-xml.ts`; corpus `fuzz/s3_reply/`.
- **`r2_event`** (`r2`): byte 0 picks the boundary (even: one R2 event
  notification, odd: a Queues pull reply) and, with bit 1, the
  destination's key prefix (clear: none, set: `library/`). Parsing throws
  only its own parse error; an event over 1 MiB is refused as too large.
  An accepted event yields at most one change, with a non-empty key
  without NUL, within 1,024 bytes, listing fields only on an upsert and no
  version or sequencer, and an independent walk of the same JSON finds
  exactly that change, and accepts nothing the reader refuses; events for
  another account or bucket, or keys outside the prefix, are skipped
  before the key is checked. An accepted reply says `success: true` and
  lists at most 100 deliveries, one per message, each with the message's
  own non-empty lease id within 4,096 bytes and a body that is either the
  text as sent or, read by the oracle's own base64 decoder, its bytes; a
  refused reply said `success: false`. Readers in `src/r2-events.ts`;
  corpus `fuzz/r2_event/`.
- **`cloudflare_reply`** (`r2`): byte 0 modulo 6 picks the reader: the
  bare envelope (0), an account list (1), a bucket create reply (2), a
  permission group list searched for the bucket item group (3), a token
  create reply (4) or a bucket name (5), the same framing as the Rust
  `cloudflare_api` target's first six readers. A refusal keeps at most 4
  errors, each message within 160 characters without control characters,
  and only for a reply whose `success` is `false`. An accepted reply
  agrees with an independent walk of the same JSON: account, group and
  token ids are the reply's own 32 hex digits, lowercased; a token value
  is the reply's own printable value; a bucket create counts as already
  owned exactly when the reply refused with code 10004; and a bucket name
  passes exactly when the oracle's own reading of the naming rules
  accepts it. Readers in `src/cloudflare-api.ts`; corpus
  `fuzz/cloudflare_reply/`.
- **`sidecar`** (`r2`): byte 0 modulo 4 picks the ETag the object has
  now (a multipart ETag, another quoted one, an empty one or an unquoted
  one); the rest is the integrity sidecar R2 returns for it, as the native
  guest or this one wrote it. The reader never throws. It keeps a record
  exactly when the body is UTF-8 JSON for an object naming that ETag, and
  then keeps `sha256_hex` and `commit_token` only when they are strings.
  Records written as the store writes them read back exactly and are
  dropped under any other ETag. Reader `parseSidecar` in `src/store.ts`;
  corpus `fuzz/sidecar/`.
- **`delete_condition`** (`r2`): an even byte 0 takes the rest as the ETag
  a version-checked delete is conditioned on, an odd one puts it in quotes
  first. The ETag comes from the service's listing. An accepted one must
  read back, through the oracle's own character-by-character `If-Match`
  parser, as exactly one strong ETag equal to the identity: never `*`, a
  list or a weak tag. An ETag is refused exactly when it is empty or holds
  a quote, `*`, a comma, a space, a control or a non-ASCII character.
  Reader `deleteCondition` in `src/store.ts`; corpus
  `fuzz/delete_condition/`.

- **`s3_event`** (`s3`): byte 0 picks the destination's key prefix
  (even: none, odd: `library/`) and the rest is one message from the
  bucket's notification queue (the framing and seeds of the Rust target
  this guest replaced). Parsing throws only its own parse error and
  answers the same twice; a body over 1 MiB is refused as too large; every
  reported change has a non-empty key without NUL, within 1,024 bytes,
  with listing fields only on an upsert. Whenever the parser accepts a
  message, an independent walk of the same JSON, with its own
  percent-decoder, finds exactly the same changes in the same order. Keys
  are form-decoded only in S3 event records (direct or inside one SNS
  envelope); EventBridge keys arrive decoded. A key outside the bucket or
  prefix is skipped before it is checked, so a broken key elsewhere in the
  bucket does not fail the message. Reader `parseS3Event` in
  `src/s3-events.ts`; corpus `fuzz/s3_event/`.
- **`sqs_reply`** (`s3`): byte 0 picks the reader (even: an SQS
  `ReceiveMessage` reply, odd: the error an SQS reply names). An accepted
  reply lists at most 10 messages, and agrees with an independent walk of
  the same JSON: each message's body as sent and its receipt handle,
  non-empty, printable and within 4,096 bytes; a reply that walk accepts
  is never refused. The error text never throws, holds no control
  characters, is cut to 512 characters and is exactly the reply's code
  (without its namespace) and message. Readers in `src/s3-events.ts`;
  corpus `fuzz/sqs_reply/`.
- **`aws_config`** (`s3`): byte 0 modulo 4 picks the reader: a shared
  credentials file (0), a shared config file (1), the instance or
  container credentials JSON (2), or the instance's role list (3); bit 4
  resolves the `work` profile instead of `default`. The files' reader
  agrees with a character-by-character restatement (sections, lower-case
  keys, inline comments only after white space, indented lines dropped,
  a 64 KiB, 256-section and 256-key cap, and the same refusals), and the
  profile resolves to the same key, refusal or unsupported source as the
  restatement's. A credentials reply gives the same key and expiry as an
  independent walk, or the same refusal; every key part is printable
  ASCII within its cap. Files written from random models read back
  exactly. Readers in `packages/bucket-store/src/aws-config.ts` (shared with
  the `cloudwatch` guest); corpus `fuzz/aws_config/`.

### Storefront guests

The `chirp`, `libro`, `graphicaudio` and `librivox` guests read their store's catalog
answers inside the jailed isolate; the records they build reach Discover,
purchase links, prices and title dialogs, and name the audio samples the
host downloads. They also read the account holder's own state (listening
position, finished marks, ratings and review), which the host merges into
the patron's library. Each guest's `test/fuzz.test.ts` (catalog) and
`test/fuzz-personal.test.ts` (personal state) replay the corpus under its
`fuzz/` and run seeded mutation fuzzing (on the bytes, and on the
parsed JSON tree or spliced page fragments) against an independent oracle, in `npm test` (the `workerd_guests` check).
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

- **`librivox_books`**: an answer of LibriVox's audiobooks feed, as JSON
  text. Every refusal is `unavailable`, and reading answers the same twice.
  Each book's id is one the answer holds, 1 to 9 digits with no leading
  zero, and none is given twice; every link of its record is `https` on
  `librivox.org` or `archive.org` with no port; every section's file is one
  name inside one item, so its download link is exactly
  `/download/<item>/<name>`; and its chapters start at 0 and only go
  forward. Reader `publishedBooks` in `source-librivox/src/books.ts`;
  corpus `fuzz/librivox_books/`.
- **`librivox_archive`**: an item's metadata or a search answer of the
  Internet Archive, as JSON text, read as both. Titles are not blank; an
  MP3 is listed under its own name, a single name inside the item, and its
  size and length are positive safe integers and its MD5 32 lower-case hex
  digits when it has them. Readers `itemMp3s` and `searchTitles` in
  `source-librivox/src/archive.ts`; corpus `fuzz/librivox_archive/`.
- **`chirp_catalog_detail`**: the input is the whole answer, as JSON text.
  An answer whose `data.audiobook` is missing or null names no record; any
  other answer that does not read is refused as `unavailable`, and reading
  answers the same twice. A record keeps the audiobook's string `id` as
  its product id, which is not blank, and has a non-blank title. It has a
  sample only when `sampleUrl` is a string, and then that string trimmed
  (Unicode white space, by the oracle's own table): an absolute `https`
  link with a host and no white space or control characters, and such a
  string is always kept. Reader `audiobookDetailRecord` in
  `source-chirp/src/catalog.ts`; corpus `fuzz/chirp_catalog_detail/`.
- **`chirp_pricing`**: one product's current pricing, as JSON text. A
  refusal is `unavailable`. A price is 0 to 10,000,000 cents in USD, reads
  `FREE` exactly at 0 and is an amount the answer states. A regular price is
  `discountedPriceCents`, above the price; a sale end comes only with one,
  and is the last second of the UTC day `timeLeftInDays` days ahead. Readers
  `readPricing` in `source-chirp/src/client.ts` and `applyPricing` in
  `source-chirp/src/records.ts`; corpus `fuzz/chirp_pricing/`, replayed and
  mutated by `test/fuzz-pricing.test.ts`.
- **`libro_catalog`**: one Libro.fm catalog answer from the app API. The
  first byte picks the reader: an even byte is an `explore/search` page
  (the second byte is the row limit), an odd byte an
  `explore/audiobook_details` body; the rest is the body, read as text the
  way `Response.text()` reads it. Text that is not JSON is refused, and an
  answer is accepted exactly when its envelope has the documented shape
  (objects where the API sends objects, a list or nothing where it sends
  rows); every refusal is `unavailable`. An accepted page keeps exactly the
  first `limit` rows with an ISBN (a string, or a safe integer, not blank)
  and a title (`title`, or `name` when there is no `title`), in order, each
  with its trimmed ISBN and title, a non-blank product id, a storefront URL
  and never a scheme-relative cover. A details body's audiobook, related
  titles and sale flag follow the same rows and `purchase_info.for_sale`
  (missing means for sale); a price appears only when
  `purchase_info.price` does, always in USD and, for the API's
  `digits.dd` form, exactly that many cents; whether it is sold for credits
  is `purchase_info.credit_restricted` turned around, and unsaid when that is
  no boolean; the sample is `data.sample_url` trimmed when it is a usable `https` link, and nothing
  otherwise. Readers `parseSearchPage` and `parseDetails` in
  `source-libro/src/catalog.ts`; corpus `fuzz/libro_catalog/`.
- **`graphicaudio_catalog`**: one product page as GraphicAudio's public
  Magento store sends it, read as text the way `Response.text()` reads it.
  The oracle reads the raw text, not the parsed tree. Reading never throws
  and gives the same record twice. A page with neither Magento's
  `catalog_product_view_id_` tag nor a `data-product-id` attribute (in any
  case) has no record. When the tag is followed by digits, the record's id
  is the first tag's digits; any id is 1 to 20 ASCII digits found in the
  page, unless a character reference could decode to them. The title,
  credit names and genre names are non-blank, trimmed and on one line; an
  ISBN is 13 digits and the only identifier; the running time is 1 to
  10,080 minutes, the date is `YYYY-MM-DD`, the score is 0 to 5 and a
  review count comes only with a score; a price is 0 to 10,000,000 cents
  in a three-letter currency, labelled in dollars only for USD; the
  product link, cover and sample are absolute `https` links; the synopsis
  has trimmed lines and no runs of blank lines. A record names at most one
  series, never the stand-alone pseudo-series; its series id, when it has
  one, is a lower-case series page path (`our-productions/series/….html`,
  never a letter shelf or a climbing path) found in the page, and a page
  with no series link gives none. Reader
  `parseProductDetail` in `source-graphicaudio/src/detail.ts`; corpus
  `fuzz/graphicaudio_catalog/`.
- **`graphicaudio_grid`**: one catalog grid (a search answer, a series page
  or a related block), read the same way; its products reach Discover cards
  with the price the grid shows. Reading never throws and gives the same
  products twice. A grid with no `data-price-amount` attribute (in any
  case) prices nothing; a price is a whole number of cents from 0 to
  10,000,000 labelled `FREE` at 0 and in dollars otherwise, and the
  product's catalog hit carries exactly it, in USD. A regular price is the
  old price shown beside it, and always above it. Reader
  `parseCatalogGrid` in `source-graphicaudio/src/catalog.ts`; corpus
  `fuzz/graphicaudio_grid/`. The same bytes are read for the toolbar's count
  ("Items 1-50 of 120"), by `parseGridSpan`: it gives a page size from
  1 to 200 and a total under ten million, or nothing, and nothing for a page
  without a toolbar.
- **`chirp_personal`**: one GraphQL answer, as JSON text, read both as the
  aliased by-id answer (aliases `a0` to `a2`) and as a library page. A
  refusal is `unavailable`, exactly when there is no `data` object (or no
  `currentUserAudiobooks` list).

  A title has an entry exactly when its `UserAudiobook` has a non-blank id
  and fields of the schema's types, and a library product appears once,
  from its first such row. An entry is finished exactly when `finishedAt`
  is a string.

  Its position is the whole, in-range `currentOverallOffsetMs`, always
  reported above 0 and at 0 exactly when it has a recorded time. Its
  runtime is a positive `durationMs`.

  Its rating, in `ratingSteps` (never `ratingOverall`), is the whole
  `rating` from 1 to 5. A title with no `rating` at all reports its
  ratings as changed at 1 ms: seen unrated, at the oldest time, so a
  rating cleared on Chirp clears Bookclerk's.

  Its review is non-blank, trimmed, within the host's byte bound and free
  of control characters other than line breaks and tabs, and it never
  has a headline.

  Readers `parsePersonalAnswer` and `parseLibraryPersonalPage` in
  `source-chirp/src/personal.ts`; corpus `fuzz/chirp_personal/`.

- **`chirp_mutation`**: one answer to a personal-state mutation, as JSON
  text, read for each of the five mutation fields. It is refused exactly
  when `data.<field>.errors` lists a non-empty message (a string or an
  object's `message`).

  Otherwise it is saved exactly when `data.<field>` is a JSON object, and
  missing (failed, to be retried) when it is not, so an answer that says
  nothing is never taken as saved.

  Reader `readMutationReply` in `source-chirp/src/personal.ts`; corpus
  `fuzz/chirp_mutation/`.

- **`libro_personal`**: one answer, as JSON text, read both as a
  `users/metadata/by_isbn` answer (mapped against tracks of 10, 20 and
  30 seconds) and as a `sync_library` answer. A refusal is `unavailable`,
  exactly when the answer is not an object, when `user_metadata` is
  present but not in the shape below, or when `updated_isbns` is neither
  a list nor null. An absent or null `user_metadata` means no entry.

  Metadata reads exactly when `finished` and `hidden` are booleans, null
  or absent (null or absent reads as false), and the track is a whole,
  non-negative index and finite, non-negative seconds (each may be null).
  The track is at the top of `user_metadata`, as v12 sends it, or in
  `audiobook`, as v13 does.

  The entry is finished exactly when `finished` is true. Its position is
  the earlier tracks plus the seconds (at most the track), only for a
  track the book has and never 0. A place on a track the book lacks is a
  change time with no runtime and no position.

  The taken ISBNs are exactly the positive whole numbers and
  1-to-13-digit strings of `updated_isbns`. A second test places random
  positions on random tracks and reads them back.

  Readers `parseMetadataAnswer`, `entryFor`, `parseSyncAnswer`,
  `trackFromPosition` and `positionFromTrack` in
  `source-libro/src/personal.ts`; corpus `fuzz/libro_personal/`.

- **`graphicaudio_personal`**: one `api/bookmark` answer, as JSON text. A
  refusal is `unavailable`, exactly when the answer is not an object.

  A bookmark reads exactly when `bookmark` is a whole number of
  milliseconds up to 1,000 hours, sent as a JSON number or as a string of
  up to 16 digits (the live API sends strings). Its time is `timestamp`
  seconds when that is a positive whole number (either form) up to the
  year 9999, else none. The entry carries the position only above 0. A
  `bookmark` that is present, not null and does not read is told apart
  from none, so the title is left out.

  Readers `parseBookmark` and `entryFor` in
  `source-graphicaudio/src/personal.ts`; corpus
  `fuzz/graphicaudio_personal/`.

- **`graphicaudio_running_time`**: the text of one products-list
  `Running Time`, which becomes the runtime a position is matched on. It
  never throws.

  The seconds equal an oracle's that matches the text to one pattern per
  form (`4:29:11`, `10:30`, `10 hrs 30 mins`, `630`); a third part that is
  not 0 to 59 counts as 0. The minutes a scan lists are those, floored, and
  the entry's runtime is present only above 0 and up to 1,000 hours. The
  target is in `test/fuzz-personal.test.ts`.

  Readers `runningTimeSeconds` and `runningTimeMinutes` in
  `source-graphicaudio/src/library.ts`, and `runtimeMs` in
  `source-graphicaudio/src/personal.ts`; corpus
  `fuzz/graphicaudio_running_time/`.

### Metadata provider guests

The `openlibrary`, `audnexus` and `hardcover` guests parse upstream JSON inside the
jailed isolate. What reaches the host is the Cap'n Proto reply that
`abi_decode` and `abi_roundtrip` already cover, so these parsers guard the
records each guest returns. Each guest's `test/fuzz.test.ts` replays its
corpora under `fuzz/` and runs seeded mutation fuzzing, on the parsed JSON
tree and on its text, in `npm test` (the `workerd_guests` check).
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

- **Open Library search results** (`recordsFromSearch` in
  `crates/bookclerk-plugins/optional/metadata-openlibrary/src/openlibrary.ts`),
  under a lookup and a title search. Corpus `fuzz/search_response/`.
  Oracle: a body is refused exactly when it is not an object or its `docs`
  is not a list. Records stay within the limit, each work and edition id
  appears in the body, ISBNs have the ISBN shape, the URL names the edition
  or else the work, and covers are Open Library cover URLs. Credits are
  authors with distinct names, each author id has the `OL…A` shape and appears in
  the body, and lists stay within their caps. Every string is
  non-empty, well-formed UTF-16 and at most `MAX_TEXT` long, and the
  mapping is deterministic.
- **Audnexus books** (`recordFromBook` in
  `crates/bookclerk-plugins/optional/metadata-audnexus/src/audnexus.ts`).
  Corpus `fuzz/book/`. Oracle: a record exactly when the body has a
  ten-character ASIN and a non-blank title, and the ASIN is the first
  identifier with the asked region. Credits are distinct per role and
  capped. At most two series entries. Dates are `YYYY-MM-DD`, covers are
  `https://`, lengths and ratings are in range, and the same string rules
  as Open Library apply.
- **Audnexus chapter layouts** (`chaptersFromBody`). Corpus
  `fuzz/chapters/`. Oracle: the chapters' starts and depths equal an
  explicit-stack pre-order walk of the body, down to `MAX_DEPTH` and up to
  `MAX_CHAPTERS`. `found` exactly when that walk finds any. Durations are
  positive safe integers.
- **Audnexus authors** (`personFromAuthor`, which answers `person`).
  Corpus `fuzz/author/`. Oracle: the ABI's `person` rules, restated: at
  most one biography and one picture, the biography as plain text of 1 to
  32 KiB, the picture an `https://` address that parses.
- **Open Library edition placement** (`worksFromPlacement` and
  `audioEditionsFromSearch`, which answer `editions`). Corpora
  `fuzz/placement_response/` and `fuzz/audio_response/`, replayed in
  pairs. Oracle: a body is refused exactly when it is not an object or
  its `docs` is not a list. Each work appears once and is named in the
  body, each asked ISBN is placed at most once and only when asked, ISBN
  lists stay within the group cap without repeats, audio records are
  narrations whose edition id is named in the body, and the groups built
  from both answers pass the host's own `editions` checks.
- **Hardcover GraphQL answers** (`recordsFromLookup`, `recordsFromSearch`
  and `groupsFromPlacement` in
  `crates/bookclerk-plugins/optional/metadata-hardcover/src/hardcover.ts`).
  Corpora `fuzz/lookup_response/`, `fuzz/search_response/` and
  `fuzz/placement_response/`. Oracle: a body is refused exactly when it is
  not an object or has no `data` object (and a search whose `search` is
  not an object). Every ISBN is an ISBN-13 that the body names, itself or
  as its ISBN-10, and every ASIN is named in the body; lookup and
  placement records carry an identifier and a declared carrier whose
  realisation matches it, and only audio records carry a length. Search
  records carry no identifier and overlap the asked title. Covers are
  `https`, book URLs are Hardcover book pages, dates are `YYYY`,
  `YYYY-MM` or `YYYY-MM-DD`, ratings are in range, credits are distinct
  per role, lists stay within their caps, and every string is non-empty,
  trimmed, well-formed UTF-16 and within its cap. Groups pass the host's
  own `editions` checks and name no work identifier.
- **Hardcover sign-in** (`parseRelaySession`, `parseFinishForm`,
  `parsePickupReply`, `parsePickupMessage`, `parseTokenReply`,
  `decodeCredentials` and `parseMe` in
  `crates/bookclerk-plugins/optional/metadata-hardcover/src/signin.ts`).
  Corpora `fuzz/relay_session/`, `fuzz/finish_form/`,
  `fuzz/pickup_reply/`, `fuzz/pickup_message/`, `fuzz/token_reply/`, `fuzz/credentials/` and
  `fuzz/me_response/`. Oracle: an accepted relay session repeats the body,
  its `state` is its session id, and its start and pickup URLs are on
  `link.bookclerk.app`; an accepted finish form holds one code of the
  relay's alphabet, however it was spaced or cased; a pickup reply is read
  by its status, and its sealed message or tries left repeat the body; an
  opened pickup names `https://api.hardcover.app` as issuer; an accepted token reply is a
  `Bearer` token with a positive lifetime of at most a year and keeps the
  old refresh token only when none was sent; an accepted credential blob
  is version 1, repeats its fields and survives a round trip; and an
  account id is Hardcover's positive user id in decimal. `test/link.test.ts`
  also checks that a sealed pickup opens only with the right key.
- **Hardcover shelves** (`booksFromMatch`, `entriesFor` and
  `mutationAnswers` in
  `crates/bookclerk-plugins/optional/metadata-hardcover/src/personal.ts`,
  and `wantedRowsFromBody` and `wantedTitlesFromBody` in `src/wanted.ts`).
  Corpora `fuzz/match_response/`, `fuzz/shelf_response/`,
  `fuzz/mutation_response/`, `fuzz/wanted_rows/` and `fuzz/wanted_books/`. Oracle: a match answer names only titles
  that were asked, a title whose book is already known keeps it, and every
  other book is one the answer listed; shelf entries are keyed by their
  book, carry Hardcover ids, half-star ratings, real `YYYY-MM-DD` days and
  capped texts; a mutation answer answers only the steps sent, with
  Hardcover ids and short, printable errors; a want-to-read page lists each
  book once and names a next page exactly after a full one; and its titles
  keep every bound the host checks. The host checks the entries
  again with the `personal_state_reply` target.

### Wikipedia guest

The `wikipedia` metadata provider reads Wikidata and Wikipedia JSON
inside the jailed isolate. What reaches the host is a `passages` or
`person` reply the [`metadata_passages_reply`](#rust-boundaries) and
`metadata_person_reply` targets already cover, so these readers guard the
passages, biographies and pictures the guest returns.
`test/fuzz.test.ts` replays the corpora and runs seeded mutation fuzzing
(on the parsed JSON tree and on the text) in `npm test` (the
`workerd_guests` check). `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another
run. An answer with an `error` member may only throw the guest's own
`ProviderFailure`.

- **Wikidata searches** (`itemsFromSearch` in
  `crates/bookclerk-plugins/optional/metadata-wikipedia/src/wikipedia.ts`).
  Corpus `fuzz/search_response/`. Oracle: at most `MAX_ITEMS` distinct
  item ids, each `Q` and 1 to 12 digits.
- **Wikidata Query Service ISBN answers** (`itemsFromIsbnQuery`). Corpus
  `fuzz/isbn_query_response/`. Oracle: at most `MAX_ITEMS` distinct item
  ids, each `Q` and 1 to 12 digits.
- **Wikidata item reads** (`factsFromEntities`). Corpus
  `fuzz/entities_response/`. Oracle: at most `MAX_ITEMS` items, each
  with valid item ids for the works it is an edition of, and sitelinks
  only in the asked languages, with titles of 1 to 255 characters free of
  control characters and of the characters a page title cannot hold.
- **Wikipedia article reads** (`articleFromQuery` and `passageOf`).
  Corpus `fuzz/article_response/`. Oracle: the ABI's passage rules,
  restated: kind `plot`, the asked language, text of 1 to
  `MAX_PASSAGE_BYTES` that encodes to UTF-8 unchanged and holds no
  control characters but tab and line breaks, a permanent `https://`
  link to that language's Wikipedia, a numeric revision, the
  `CC-BY-SA-4.0` licence and a bounded title.
- **People on the Query Service** (`personFromQuery` in
  `src/people.ts`). Corpus `fuzz/person_query_response/`. Oracle: one
  item id that the answer holds, or nobody.
- **A person's item** (`personFacts`). Corpus
  `fuzz/person_entities_response/`. Oracle: sitelinks and picture names
  within Wikipedia's title rules.
- **Article introductions** (`biographyOf`). Corpus
  `fuzz/article_response/`. Oracle: the ABI's biography rules, restated.
- **Commons pictures** (`pictureFromQuery`). Corpus
  `fuzz/picture_response/`. Oracle: the ABI's picture rules, restated,
  with an image on `upload.wikimedia.org`.

### Global catalog guest

The `catalog` metadata provider reads the catalog service's JSON inside
the jailed isolate. What reaches the host is a `metadata` reply the
[Rust boundaries](#rust-boundaries) already cover, so these readers guard
the records, plots and biographies the guest returns. `test/fuzz.test.ts`
replays the corpora and runs seeded mutation fuzzing (on the parsed JSON
tree and on the text) in `npm test` (the `workerd_guests` check).
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run. A malformed answer may
only throw the guest's own `ProviderFailure` or `IntakeFailure`.

- **Offer answers** (`parseOfferAnswers` in `src/intake.ts`). Corpus
  `fuzz/offer_answer/`. Oracle: one answer per offer, each the word the
  catalog sent when it is a known one and `refused` when it is not, so a
  malformed answer never asks for an upload.
- **Claim answers** (`parseClaimAnswers` in `src/intake.ts`). Corpus
  `fuzz/claim_answer/`. Oracle: one answer per claim, each the word the
  catalog sent when it is a known one and `refused` when it is not.
- **Sign-in answers** (`parseSession` in
  `crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts`).
  Corpus `fuzz/session_answer/`. Oracle: the token and life the answer
  names, a token that fits a header and a life of at most a day.
- **Explicit global search** (`parseSearch`). Corpus `fuzz/search_answer/`.
  The oracle checks rank order against raw input, unique work ids, bounded
  display strings, page length, numeric scores and the semantic flag.
- **Title expansions** (`parseTitleRecords`). Corpus `fuzz/title_answer/`.
  A separate check verifies unique, correctly typed ids and compares the
  returned fields to the records in the input.
- **Lookup answers** (`parseRows`). Corpus `fuzz/lookup_answer/`. Oracle:
  exactly the rows an independent filter finds well formed under the asked
  prefix, sorted by key.
- **Records answers** (`parseRecords`, then `recordOf`, `passages` and
  `person` in `src/books.ts`). Corpus `fuzz/records_answer/`. Oracle:
  every record's id, type and texts are in the answer, a plot or biography
  keeps its own revision and licence, and the ABI's passage and biography
  rules, restated.

`tools/catalog/plugin-contract.test.ts` also drives the guest's client
against the Worker's code, pins the answers these tests replay and checks
the guest's title normalization against the Worker's on mutated seeds of
`corpus/names/`. `tools/catalog/plugin-contribution.test.ts` drives the
guest's contributions against the Worker's intake, and makes claims of
altered store listings: whatever a store wrote, the Worker's parser must
accept the claim and read the same facts.

### Audiobookshelf guest

The Audiobookshelf plugin reads the sessions a server keeps inside the
jailed isolate. What reaches the host is a `listeningSessions` reply the
[`listening_history_reply`](#rust-boundaries) target already covers, so
this reader guards the sessions the guest returns. `test/history.test.ts`
replays the corpus and runs seeded mutation fuzzing on its text in
`npm test` (the `workerd_guests` check). `FUZZ_SEED` and
`FUZZ_ITERATIONS` pick another run.

- **Session pages** (`readHistory` in
  `crates/bookclerk-plugins/optional/integration-audiobookshelf/src/history.ts`).
  Corpus `fuzz/abs_sessions/`. Oracle: a body is refused only with the
  guest's own `AbsFailure`. Every session it keeps names a book, ends no
  earlier than it began, and has a finite time heard above zero. The
  cursor it writes reads back, and it either moves on one page or ends
  the pass with a floor no lower than before.

### Discord guest

The Discord plugin reads what the hosted bot sends inside the jailed isolate.
`test/fuzz.test.ts` replays the corpora and runs seeded mutation fuzzing (on
the parsed JSON tree and on the text) in `npm test` (the `workerd_guests`
check). `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run. The other
direction, what the plugin sends, goes through the bot's own parsers in
`test/guest.test.ts`.

- **Bot message** (`parseFrame` in
  `crates/bookclerk-plugins/optional/integration-discord/src/frames.ts`).
  Corpus `fuzz/frame/`. Only literal `true` on a search's `withAccess`
  field enables a private first result. A `wish` request requires one
  valid opaque `wishlistId`. Oracle: a table with one regular expression per
  field of each message. The result matches it exactly, so nothing the
  protocol doesn't name is kept.
- **Registration reply** (`parseRegistered` in `src/connection.ts`). Corpus
  `fuzz/registered/`. Oracle: an independent reading of the JSON. An id is
  taken exactly when it is 22 base64url characters.
- **Private selection** (`open` in `src/selections.ts`). The
  `fuzz/selection/` corpus pairs synthetic tokens with their plaintext.
  Node's crypto API constructs the test tokens independently of the guest.
  The oracle checks each ID byte and accepts only expiries 1 to 900 seconds
  ahead. Tests mutate both authenticated payloads and wire values, reject
  truncated or altered tokens, and check that changing the library,
  registration secret, Discord user, linked patron or purpose prevents reuse.
  The wishlist purpose cannot open book and shelf selections.

### Bestseller lists guest

The `bestsellers` storefront reads upstream lists inside the jailed
isolate: the American Booksellers Association's IndieBound bestseller
page (HTML) and Apple's chart feeds
and Search API lookups (JSON). What reaches the host is
a feed page the [`feed_reply`](#rust-boundaries) target already covers, so
these readers guard the entries the guest returns. `test/fuzz.test.ts`
replays the corpora and runs seeded mutation fuzzing (on the parsed JSON
tree and on the text) in `npm test` (the `workerd_guests` check).
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

- **IndieBound lists** (`abaLists` in
  `crates/bookclerk-plugins/optional/feeds-bestsellers/src/aba.ts`), read only up to
  `MAX_PAGE_BYTES`. Corpus `fuzz/aba_page/`.
- **Apple Books charts** (`appleChart` and `appleListEntries` in
  `src/apple.ts`). Corpus `fuzz/apple_chart/`. Oracle: a body is refused
  exactly when its `feed` is not an object; at most `MAX_ENTRIES`
  entries with positions that only go up, each Apple id once, digits
  only and present in the input, and a cover ISBN only when it is valid
  and named in the cover URL. The list entries built from a chart, with
  or without a confirmation set, keep the list oracle below, and an
  ebook entry is kept only when the set confirms its Apple id.
- **Apple lookups** (`lookedUpEbooks` in `src/apple.ts`). Corpus
  `fuzz/apple_lookup/`. Oracle: a body is refused exactly when its
  `results` is not a list (Apple's `errorMessage` reply fails the read),
  at most twice `MAX_ENTRIES` ids, each a positive whole number named in the
  input.

Oracle for the list entries of every source, read from the input and the host's feed rules: at most
`MAX_ENTRIES` entries, ranks that start at 1 and never go down, each
ISBN-13 once, with a valid check digit and present in the input, trimmed
text within `MAX_TEXT` bytes with no control character, a non-empty
title, positive previous ranks and weeks on the list, `https://` covers,
and each entry becoming a feed entry of its list's carrier that names
only its ISBN, with the source's product id when it has one.

### Media download guest

The `media_download` guest decides which URLs it requests: the host's URLs and every
redirect `Location` an upstream server sends. It also passes header values
both ways: the host's validators out as request headers, and an upstream
server's caching headers back in its answer, and it decides from an answer's
`Content-Type` whether to keep an image or an audio sample, and from its
`Content-Range` whether a body is the range the host asked for. Its
`test/fuzz.test.ts` replays `fuzz/url/`, `fuzz/location/`, `fuzz/header/`,
`fuzz/content-type/` and `fuzz/content-range/` and runs seeded text mutations in
`npm test` (the `workerd_guests` check); `FUZZ_SEED` and `FUZZ_ITERATIONS`
pick another run.

- **Cover URL policy** (`checkUrl` in
  `crates/bookclerk-plugins/platform/media-download/src/fetcher.ts`). Oracle,
  written from the policy and the WHATWG URL rules: accept exactly an
  `https` URL with the default port, no credentials, no control characters
  or spaces, at most 4096 code units, and a hostname whose labels are
  non-empty and whose last label is not a number (the URL parser's IPv4
  test) or a bracketed address. Accepted URLs are canonical and
  idempotent.
- **Redirect chains** (`fetchOne`). Mutated `Location` chains: every
  request is a policy URL, each hop is the previous `Location` resolved
  against the URL that sent it, no more than `MAX_REDIRECTS` are followed,
  and a body is stored only after a chain the policy allowed in full.
- **Header values** (`headerValueOk`, `checkParams` conditions and
  `passHeaders`). Oracle, written from the ABI's `maxDownloadHeaderBytes` and
  the visible-ASCII part of RFC 9110's `field-value`: a value passes
  exactly when it is at most 1024 bytes of tab, space and `VCHAR`. A
  condition outside that is refused, and a response header outside it is
  dropped from the answer.
- **Answer types and media** (`maybeImage`, `maybeAudio`, `fetchOne` and
  `checkParams`'s `media`). Oracle, written from the documented lists and
  RFC 9110's media-type syntax: with no type or an empty one the body is
  kept; otherwise the type before the first `;`, without surrounding spaces
  and tabs and compared without ASCII case, must be an `image/` type for an
  image, an `audio/` type, `video/mp4` or `application/ogg` for audio, or a
  generic octet stream for either. Each kind sends its own `Accept`. A
  `media` other than `image`, `audio` or absent is refused.
- **Content ranges** (`completeLength` and `fetchOne` with a range). Oracle,
  written from RFC 9110's `bytes` range grammar with exact integers: a body
  is kept only from a `206` whose `Content-Range` names exactly the first
  and last byte asked for and a longer complete length of at most 15
  digits. That length is the one answered.

### Cloudflare relay guest

The `cloudflare_relay` guest and the relay Worker it deploys parse what
the other end sends: the plugin parses the relay's frames, request heads
and notices, and the relay parses the plugin's frames and response heads; each parses
the other's live frames.
Both run `crates/bookclerk-plugins/optional/ingress-cloudflare/src/protocol.ts`.
The guest's guided setup also reads the Cloudflare API's answers.
Its `test/fuzz.test.ts` replays `fuzz/frame/` (hex bytes), `fuzz/head/`,
`fuzz/notice/`, `fuzz/live/` (hex bytes) and `fuzz/api/` (API answer
JSON) and runs seeded byte and text mutations in `npm test`
(the `workerd_guests` check); `FUZZ_SEED` and `FUZZ_ITERATIONS` pick
another run.

- **Frames** (`FrameReader`). Oracle: an independent decoder over the
  whole input (a 4-byte big-endian length up to `MAX_HEAD_BYTES`, then
  that many bytes of valid UTF-8). The reader gives the same head and the
  same remaining bytes whatever the chunk boundaries, and fails on a
  stream that ends inside the head.
- **Heads** (`parseRequestHead`, `parseResponseHead`). Oracle, written
  from RFC 9110's token and `field-value` grammar and the host's origin
  limits: a method token of at most 32 bytes, a target of one `/` and
  visible ASCII without `#`, at most 128 lowercase header fields and
  64 KiB of names and values, no connection fields, no provider or
  forwarding fields in a request, `upgrade` only as `true` on a `GET`, a
  status of 101 or 200 to 599. An accepted head survives `encodeFrame` and
  a second parse unchanged.
- **Notices and client addresses** (`parseNotice`, `isIpAddress`). Oracle
  for addresses: Node's `net.isIP`, less IPv6 zones, which the host's
  parser refuses too. A notice is accepted exactly when it is a JSON object
  of at most 256 characters with `t = "request"` and an id of 1 to 64
  letters, digits and dashes.
- **Live frames** (`parseLiveFrame`). Oracle: an independent decoder of
  the layout (an op byte of 1, 2 or 3, an id length, an id of 1 to 64
  letters, digits and dashes, then the payload) within the host's 256 KiB
  frame limit, with text and close reasons valid UTF-8 and close codes
  those RFC 6455 lets an endpoint send (1000 to 1003, 1007 to 1014, 3000
  to 4999) with at most 123 bytes of reason. An accepted frame encodes
  back to the same bytes.
- **API answers** (`parseEnvelope` in `src/api.ts`, `parseAccounts`,
  `parsePermissionGroup` and `parseMintedToken` in `src/tokens.ts`,
  `parseScriptState` in `src/cloudflare.ts`). Oracle: the rules restated
  over `JSON.parse`'s value (a success only with a 2xx status and
  `success: true`, Cloudflare's first error message cut to 200
  characters, ids of 32 lowercase hex digits checked by character, a new
  token's value printable ASCII of 1 to 1,024 bytes, a Worker a relay
  only when it carries the relay's migration tag).

### ngrok guest

The `ngrok` guest parses everything on its agent connection: muxado
frames and RPC replies from ngrok's servers, and, inside each proxied
stream, the proxy header and the HTTP/1.1 request any internet client
sends, and the WebSocket frames that client sends after an upgrade.
`crates/bookclerk-plugins/optional/ingress-ngrok/test/fuzz.test.ts`
replays `fuzz/frame/`, `fuzz/chunked/`, `fuzz/proxy/`, `fuzz/rpc/` and
`fuzz/wsframe/` (hex bytes) and `fuzz/head/` (a JSON string per head), and runs seeded byte and
text mutations in `npm test` (the `workerd_guests` check); `FUZZ_SEED` and
`FUZZ_ITERATIONS` pick another run.

- **Frames** (`FrameReader` in `src/mux.ts`). Oracle: an independent
  decoder of muxado's framing (a 24-bit length up to the 256 KiB window, a
  type and flag nibble, a 31-bit stream id; RST and WNDINC carry one
  32-bit word, GOAWAY at least two; no DATA on stream 0; unknown types
  skipped). The reader gives the same frames and leftover bytes whatever
  the chunk boundaries.
- **Request heads** (`parseRequestHead` in `src/http1.ts`). Oracle, written
  from RFC 9110 and RFC 9112: an accepted head has a token method other
  than `CONNECT`, an origin-form target, `HTTP/1.1` or `HTTP/1.0`, at most
  128 lowercase token field names and values without CR, LF, NUL or
  surrounding spaces; its body framing matches an independent restatement
  of section 6 (Transfer-Encoding with Content-Length refused, only a lone
  `chunked` coding, one decimal Content-Length); bytes after the head
  change nothing.
- **Chunked bodies** (`ChunkedDecoder`). Oracle: an independent decoder of
  section 7.1 (hex sizes of at most 8 digits with extensions, CRLF after
  each chunk, trailers to an empty line). The decoder gives the same body
  and trailing bytes whatever the chunk boundaries, and never accepts what
  the oracle refuses.
- **Proxy headers** (`parseProxyHeader` in `src/messages.ts`). Oracle: an
  independent little-endian length read (at most 16 KiB, high word zero)
  and `JSON.parse` of an object; an accepted header survives
  `encodeProxyHeader` and a second parse.
- **RPC replies** (`parseRpcObject`). Oracle: `JSON.parse` of the same
  UTF-8 text, with only JSON's own whitespace around it.
- **WebSocket frames** (`FrameDecoder` in `src/ws.ts`). Oracle: an
  independent decoder of RFC 6455 section 5 over the whole input (masked
  client frames, no reserved bits, minimal lengths, final control frames
  of at most 125 bytes, continuation only inside a message, UTF-8 text and
  close reasons, close codes from the wire set, a message cap checked as
  each header arrives). The decoder gives the same messages and the same
  close code whatever the chunk boundaries.

### Cloudflare DNS guest

The `cloudflare_dns` guest reads three things it did not produce: the
address echo's answer, the Cloudflare API's answers, and the host name
the operator typed.
`crates/bookclerk-plugins/optional/ingress-cloudflare-dns/test/fuzz.test.ts`
replays `fuzz/address/` (a family digit, a space, then the body with
`\n` for a newline), `fuzz/api/` (API answer JSON) and `fuzz/hostname/`,
and runs seeded text mutations in `npm test` (the `workerd_guests` check);
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

- **Echo answers** (`parseEchoAnswer`, `isPublicAddress` in
  `src/address.ts`). Oracle: Node's `net.isIPv4` and `net.isIPv6` (less
  zones) decide what is an address, the WHATWG URL serializer gives the
  canonical IPv6 text, and a `net.BlockList` of the special-purpose ranges
  decides what is public.
- **API answers** (`parseEnvelope`, `parseZone`, `parseRecords` in
  `src/dns.ts`; `parseAccounts`, `parsePermissionGroup` and
  `parseMintedToken` in `src/tokens.ts`, for the guided setup). Oracle:
  the envelope, zone, record, account, permission group and new token
  rules restated over `JSON.parse`'s value (a success only with a 2xx
  status and `success: true`, Cloudflare's first error message cut to 200
  characters, ids of 32 lowercase hex digits checked by character, a
  zone's account kept only when it is such an id, only records named
  exactly the host name, a new token's value printable ASCII of 1 to
  1,024 bytes).
- **Host names** (`parseHostname`, `zoneCandidates`). Oracle: RFC 1035's
  label rules restated character by character (at most 253 bytes, at
  least two labels of 1 to 63 letters, digits and inner dashes, no `xn--`
  label, a top label that starts with a letter); each zone candidate is a
  parent of the name.

### Cloudflare Tunnel guest

The `cloudflare_tunnel` guest parses everything on its edge connection:
HTTP/2 frames and HPACK header blocks, the Cap'n Proto RPC messages on
the control stream, the request fields any internet client sends, and the
WebSocket frames that client sends after an upgrade. Its guided setup
reads the Cloudflare API's answers.
`crates/bookclerk-plugins/optional/ingress-cloudflare-tunnel/test/fuzz.test.ts`
replays `fuzz/h2/`, `fuzz/hpack/`, `fuzz/capnp/` and `fuzz/wsframe/` (hex
bytes), `fuzz/head/` (a JSON field list) and `fuzz/api/` (API answer
JSON), and runs seeded byte and text
mutations in `npm test` (the `workerd_guests` check); `FUZZ_SEED` and
`FUZZ_ITERATIONS` pick another run.

- **HTTP/2 frames** (`FrameReader` in `src/h2.ts`). Oracle: RFC 9113's
  framing rules restated over the whole input (the preface, then
  SETTINGS; frames up to 16 KiB; each type's stream and size rules;
  padding and priority; header blocks joined across CONTINUATION up to
  256 KiB; setting values; no PUSH_PROMISE; unknown types skipped). The
  reader gives the same frames and error code whatever the chunk
  boundaries.
- **Header blocks** (`HpackDecoder` in `src/hpack.ts`). Oracle: an
  independent RFC 7541 decoder (its own integer, string and table code,
  Huffman strings decoded by prefix lookup). A separate property encodes
  random octets with an encoder written from the code table and checks
  they decode back.
- **RPC messages** (`MessageFramer`, `readIncoming` in `src/capnp.ts` and
  `src/rpc.ts`). The framer and reader give the same answer whatever the
  chunk boundaries, fail only with `CapnpError`, and the message kind
  matches its union tag read straight from the bytes. The connector's own
  messages and the edge's answers are checked byte for byte against the
  reference encoder in the unit tests.
- **Request fields** (`requestHead` in `src/agent.ts`). Oracle: RFC 9113
  section 8.3 restated (pseudo-fields first, `:method` and `:path` once,
  a token method, an origin-form path, lowercase names, no CR, LF or NUL
  in values).
- **WebSocket frames** (`FrameDecoder` in `src/ws.ts`). As in the ngrok
  guest.
- **API answers** (`parseEnvelope`, `parseAccounts`, `parseTunnel`,
  `parseTunnels`, `parseZone`, `parseRecords` and `parseTunnelToken` in
  `src/cfapi.ts`). Oracle: the rules restated over `JSON.parse`'s value
  (the envelope as in the Cloudflare DNS guest, a tunnel live only with a
  lowercase UUID id, a string name and no `deleted_at`, ids and records
  as in the Cloudflare DNS guest, a tunnel token printable ASCII of 1 to
  1,024 bytes).

### Webhook notifier guest

The `webhook` notifier reads a patron's address document, which the host
passes through from what the patron typed, and the receiver's
`Retry-After`, in
`crates/bookclerk-plugins/optional/notifier-webhook/src/webhook.ts`. Its
`test/fuzz.test.ts` replays `fuzz/address/` and `fuzz/retry_after/` and
runs seeded text mutations in `npm test` (the `workerd_guests` check);
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

Seeds that need an acceptable secret use `whsec_/wAQ/wAQ…`, a 32-byte key
whose base64 has a `/` every four characters. A secret written as one long
run of letters and digits after `whsec_` looks like a live signing secret
to GitHub secret scanning and raises an alert, so fixtures here and in the
tests avoid that shape (the tests build their keys at run time, and the
Standard Webhooks reference secret is joined from two parts).

- **Address documents** (`parseAddress`). Oracle: accepted exactly when
  the text is at most 4 KiB, a JSON object with only `url` and `secret`,
  both strings; the URL, trimmed, is at most 2048 characters, has no `#`,
  and parses as `http:` or `https:` with a host and no credentials; and
  the secret is `whsec_` and the canonical base64 (by Node's decoder) of
  24 to 64 bytes. An accepted address re-parses to the trimmed values, its
  label is the URL's host, its key is the decoded secret, and normalising
  it again changes nothing.
- **`Retry-After`** (`parseRetryAfter`). Oracle: up to ten digits are
  seconds; a date counts exactly when `toUTCString` prints it back
  unchanged (IMF-fixdate with the right weekday). The wait is capped at
  one hour and never negative.

### Discord webhook notifier guest

The `discord_webhook` notifier reads the link an administrator or a patron
pasted, Discord's answer, and the text of a notification, which may quote a
store or a plugin, in
`crates/bookclerk-plugins/optional/notifier-discord-webhook/src/discord.ts`.
Its `test/fuzz.test.ts` replays `fuzz/webhook_url/`, `fuzz/address/`,
`fuzz/reply/` and `fuzz/message/` and runs seeded text mutations in
`npm test` (the `workerd_guests` check); `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

Seeds and tests use `not-a-real-webhook-token` as the token. A real one is
68 characters, and a fixture of that shape looks like a live secret to GitHub
secret scanning.

- **Webhook links** (`parseWebhookUrl`). Oracle: the WHATWG parser's origin
  is one of Discord's four, there are no credentials and no `#`, the path
  split at `/` is `api`, an optional version, `webhooks`, an id of 15 to 20
  digits and a token of 20 to 128 URL-safe characters, and the query is
  empty or one `thread_id`. An accepted link posts to `discord.com` with its
  own id, token and thread; an error never quotes the link.
- **Address documents** (`parseAddress`). Oracle: at most 4,096 characters
  of a JSON object whose only key is `webhook_url`, holding a link the oracle
  above accepts. Storing it again changes nothing, and its label is the last
  four digits of the id.
- **Answers** (`readReply`). Oracle: a table of status codes, and
  `JSON.parse` for the message id, the channel id and `retry_after`. The wait is the longer
  of the header's and the body's, never sooner than asked and at most one
  hour.
- **Message text** (`webhookBody`). Oracle: every ASCII mark in the embed is
  escaped, and undoing the escapes gives the source's visible characters in
  order, up to a cut that ends in `…`. No character is split, and each
  part and the total stay within Discord's limits.

### Cloud observability guests

The `cloudwatch`, `google_cloud` and `azure_monitor` observability
destinations read token replies from Google's token endpoint and metadata
server, Microsoft Entra ID and the Azure instance metadata service, all
in the shared `packages/cloud-telemetry/src/oauth.ts`, and the start of
long OTLP export answers in `send.ts`. The Google Cloud
guest's `test/fuzz.test.ts`
(`crates/bookclerk-plugins/optional/observability-google-cloud`) replays
`fuzz/oauth_token_reply/` and `fuzz/otlp_answer_prefix/` and runs seeded mutations (edits to the JSON
tree, byte edits and splices between seeds) in `npm test` (the
`workerd_guests` check); `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another
run. An even byte 0 reads the rest as a successful reply, an odd one as a
failed reply's error.

- **Token replies** (`parseTokenReply`). Oracle: accepted exactly when
  the reply is at most 64 KiB of strict UTF-8, a JSON object whose
  `access_token` is 1 to 16,384 visible ASCII characters, whose
  `token_type`, if present, is `Bearer` in any case, and whose
  `expires_in`, if present, is a positive whole number or a string of 1
  to 12 digits naming one. The expiry is the clock plus `expires_in`
  (an hour when absent), clipped to a day.
- **Error text** (`tokenErrorText`). Oracle: the reply's `error` (or the
  nested `error.message`) and `error_description`, joined by a colon and a space, with
  every character outside printable ASCII made a space, trimmed and
  clipped to 200 characters; empty when the reply is over 64 KiB, not a
  JSON object, or names nothing.
- **Long export answers** (`rejectedInPrefix` in
  `packages/cloud-telemetry/src/send.ts`, target `otlp_answer_prefix`).
  A `2xx` answer over 64 KiB is read only that far; its rejected count is
  read from the bytes read. Oracle: on a whole, well-formed answer the
  count equals a strict reference reader's (the last field 1 varint of
  the first `partial_success`), and every cut of a generated answer that
  keeps the count reads it while every shorter cut reads none. Any input
  gives no count or a whole number up to 2^53 - 1.

The CloudWatch guest reads the AWS shared files and instance credentials
with the `s3` guest's readers, fuzzed by its `aws_config` target. The
Google Cloud guest's other inputs, the service account key and the
host's export request, come from the operator and the host.

### Records observability guests

The `loki`, `splunk_hec`, `syslog` and `gelf` observability destinations
read only the answers of the servers they send to; their batches come
from the host. Loki, a GELF HTTP input and every non-`2xx` HEC answer
are judged by status and `Retry-After` alone, in the shared
`packages/cloud-telemetry/src/http.ts` (`httpOutcome`, whose message is
the answer's text as one clipped line), and syslog and GELF over TCP get
no answer. The Splunk HEC guest's `test/fuzz.test.ts`
(`crates/bookclerk-plugins/optional/observability-splunk-hec`) replays
`fuzz/hec_answer/` and runs seeded mutations in `npm test` (the
`workerd_guests` check); `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another
run. Byte 0 picks the status, byte 1 the batch size less one, and the
rest is the answer's body.

- **HEC answers** (`hecOutcome`, through `httpOutcome`). Oracle: a `400`
  whose body is a JSON object with a whole `invalid-event-number` from 1
  to one less than the batch size is a partial success rejecting the
  events from that one on; else a whole `code` of 9 or 23 with a status
  of 400 or more is a retry; else `2xx` is ok, `408`, `429`, `500`,
  `502`, `503` and `504` are retries and anything else fails. Every
  message fits the ABI's 1 KiB and carries no control characters.

### Email notifier guest

The `email` notifier reads the operator's mail server's replies, a
patron's address document and the `to` setting, and its deliverability
check reads answers from Postmark's spam check, Cloudflare's
DNS-over-HTTPS resolver and mail-tester.com, in
`crates/bookclerk-plugins/optional/notifier-email/src/smtp.ts` and
`src/deliverability.ts`. Its `test/fuzz.test.ts` replays
`fuzz/smtp_session/` and `fuzz/checker_answers/` (the seeds of the native
guest's cargo-fuzz targets, which it replaced) and runs seeded byte
mutations in `npm test` (the `workerd_guests` check); `FUZZ_SEED` and
`FUZZ_ITERATIONS` pick another run. The parity suite,
`test/vectors.test.ts`, also checks every answer against the one the
native guest gave, from `test/fixtures/rust-vectors.json`.

- **SMTP replies, sessions and addresses** (`readReply`, `Session`,
  `parseAddress` and `parseRecipients`), corpus `fuzz/smtp_session/`. Byte
  0 picks the case. A server's byte stream is read reply by reply against
  the oracle's own line splitter, which must agree on every reply
  (incomplete, refused, or the same code, lines and length), and each
  reply drives a session in one of the three security modes. Every write
  is ASCII ending in CRLF with no bare CR or LF in a command; only `EHLO`
  and `STARTTLS` go out before TLS when the mode needs it; `AUTH` and the
  password go out only over TLS; `MAIL`, `RCPT` and `DATA` keep the
  protocol's order; the payload is the dot-stuffed message; and the
  session ends at most once. An address document is accepted exactly when
  the oracle's own address rules accept its one `email` field, and the
  saved document parses back unchanged; the `to` setting yields at most 10
  valid addresses without repeats.
- **Checker answers** (`parseSpamcheck`, `parseDohTxt` and
  `parseMailTester`), corpus `fuzz/checker_answers/`. Byte 0 modulo 3
  picks Postmark's spam check (0), a DNS-over-HTTPS TXT answer (1) or a
  mail-tester result (2); the rest is the answer body. A spam check is
  read exactly when it is a JSON object with `"success": true` and a
  finite score; it keeps at most 64 rules, each named only with a word
  from the report, and its findings never carry `skipped` advice. A DNS
  answer is read exactly when its `Status` is 0 or 3, with one record per
  TXT answer among the first 64, none longer than its data, and SPF and
  DMARC verdicts that name only the DNS check. A mail-tester answer with
  `"access": false` or that is not JSON is refused, one with
  `"status": false` waits, and a read mark lies in 0 to 10 with at most 24
  findings and a check that links the report page. Merged advice stays
  within its cap.

### Metadata file dialect guests

Two guests read sidecar files from storage the host does not control: the
shared `metadata_files` guest (`libation_json`) and the Audiobookshelf
plugin (`abs_metadata_json`, `abs_nfo`, `desc_txt` and `reader_txt`).
Each one's `test/fuzz.test.ts` replays one corpus per dialect under
`fuzz/<dialect id>/` and runs seeded byte and text mutations, spliced
across every corpus, in `npm test` (the `workerd_guests` check);
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

- **Parsing** (`parseFile` in each guest's `src/dialects.ts`, under
  `crates/bookclerk-plugins/platform/metadata-files` (`libation_json`,
  `opf`, `kodi_album_nfo` and `cue`) and `integration-audiobookshelf`).
  Oracle, written from the ABI's record rules (`validate_metadata_file_record` and
  `check_record_against_dialect`) and the dialect's manifest row: a file
  is refused only with `invalid_params`. Otherwise the record passes every
  rule the host applies, states only the row's fields and credit roles,
  and is the same on a second parse.
- **Rendering** (`renderFile`), for every row with `writes = true` (`opf`,
  `kodi_album_nfo`, `cue` and all four Audiobookshelf dialects), over every
  mutated file as the existing file, with a random record and field list
  (and, for `metadata_files`, a random list of audio files). Oracle: a
  refusal only for a file `parse` also refuses, an answer that would pass
  the size cap, a request the format cannot hold (chapters for a CUE sheet
  with several files and no audio files, past a file of unknown length or
  after the last file's known end;
  an audio file name with a double quote), a `metadata.json` number whose
  exact value a double cannot keep, an existing Audiobookshelf file with
  bytes that decode only to U+FFFD, or an Audiobookshelf NFO description
  line it would read as an underline. Chapters laid out across several
  audio files are not compared, because the CUE reader leaves them
  unstated. Otherwise the answer is within
  `MAX_METADATA_FILE_BYTES`, and a re-parse passes the same rules, reads
  back each field it was asked to write, and reads every other field (and
  every credit role the request does not state) as the existing file did.
  The Audiobookshelf oracle also checks that each such field stays stated
  or absent as before.
- **XML scanning** (`parseXml` in `src/xml.ts`), under every XML dialect's
  parse and render. It decodes only XML's five entities and numeric
  references, refuses a document type with an internal subset and nesting
  past 64 levels, so no file can make it expand; the parse oracle above
  covers it.

### Egress bridge User-Agent rule

The workerd egress bridge (`bridge/egress.js`, one file synced into
`bookclerk-workerd` and both plugin SDKs) decides on every hop whether a
request keeps the guest's own `User-Agent` (`keepsOwnUserAgent`) and sets
the host's agent otherwise (`withUserAgent`). The policy comes from the
host, but a request's host comes from the guest.
`packages/plugin-sdk/scripts/test-egress-user-agent.mjs` replays
`egress_user_agent_corpus/` and runs seeded mutations of hosts, patterns
and agents (`npm run test:egress-user-agent`, in the `plugin_sdk_abi`
check); `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

- Oracle, written from the [User-Agent](../plugins/capabilities.md#user-agent)
  rule: host and pattern are trimmed once, lose trailing dots and are
  lowercased, and one holding `%` or non-ASCII never matches. A `*` pattern
  never matches. `*.suffix` matches the suffix and any name whose labels end
  with its labels; any other pattern matches exactly. The guest's agent is
  sent only when it set one and the host matches; otherwise the policy's
  agent, or the bridge's fallback when the policy names none.

### Plugin SDK store answers

A storefront's streamed `fetchTitle` file body can be a store's `Response`.
Before the host reads it, the TypeScript SDK (`answerStep` in
`packages/plugin-sdk/src/fetch-stream.ts`, which also runs Python guests'
bodies in workerd) decides from the store's status, `Content-Range` and
validator whether the body is the promised rest of the file. The Python
SDK's test kit (`answer_step` in `fetch_stream.py`) decides the same way.
`packages/plugin-sdk/scripts/test-fetch-stream.mjs`
(`npm run test:fetch-stream`, in the `plugin_sdk_abi` check) and
`packages/plugin-sdk-python/tests/test_fetch_stream.py` both replay
`fuzz/corpus/fetch_answer/` and run seeded mutations of statuses, ranges,
offsets and validators; `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run.

- Oracle, written from the [streamed fetch](../plugins/abi.md#streamed-fetches) rules and
  read by splitting the text rather than with a regular expression: only
  spaces and tabs around a `Content-Range` are dropped, and its numbers are
  1 to 15 ASCII digits. A `416` with `bytes */<offset>` for a resumed
  request is empty. Only a `200`, or a `206` whose `bytes start-end/total`
  range is well formed and runs to the end of the file (or has a total of
  `*`), carries a body. A body from byte 0 for a resumed request whose
  validator matches the reply's (or neither has one) skips the bytes the
  host holds; otherwise it must start at the promised offset. Each seed's
  file name names the step it must take (`body-*`, `skip-*`, `empty-*`,
  `fail-*`), and the random runs must reach all four.

### Plugin SDK store pages

Guests that scrape a store's HTML read it with the SDKs' HTML reader:
`parseHtml` and `parseSelector` in `packages/plugin-sdk/src/html.ts`,
their line-by-line port `parse_html` and `parse_selector` in the Python
SDK's `html_tree.py`, and the Rust SDK's `html` module
(`crates/bookclerk-plugin-sdk/src/html.rs`). All three read the page
sans-IO and never fail on it.
`packages/plugin-sdk/scripts/test-html.mjs` (`npm run test:html`, in the
`plugin_sdk_abi` check) and `packages/plugin-sdk-python/tests/test_html_tree.py`
check the shared vectors in
`packages/plugin-sdk/scripts/fixtures/html-select-vectors.json`, then replay
`fuzz/corpus/html_parse/` and run seeded mutations of it (inserted tags,
comments, references and quotes, deleted runs and replaced bytes);
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run. The Rust reader checks
the same vectors in the plugin SDK's `tests/fuzz_corpus.rs`, which also
replays the corpus through `fuzz/oracles/html_parse.rs`, the oracle of the
`html_parse` cargo-fuzz target (the input is the page, read as UTF-8 with
invalid bytes replaced, and the selector picks are seeded from its bytes).

- Oracle: every node's parent is the element that lists it, void elements
  hold nothing, text runs are never empty or adjacent, and tag and
  attribute names hold no ASCII capitals. Writing the tree back out (text
  escaped, attributes quoted, every element closed) and reading it again
  gives the same tree. A single-compound selector built from the page
  selects exactly the elements an independent check of tag, class and
  attribute picks, in document order, and a selector list selects each
  element once, in document order. Pages nested 200,000 deep, and patterns
  that would rescan the open elements or re-copy a text run on every tag,
  parse in linear time.

## Still to add

- **A full RPC session against a scripted guest.** The messages are fuzzed
  one by one, not in the order a hostile guest could send them.
- **Fragmented (DASH) Audible downloads.** `audible_decrypt` can reach that
  path but has no seed for it, and skips its track checks there.
- **The bodies an Administrator sends about branches** (allotments,
  invites and enrollment settings), which only `serde` reads today.

## Corpora, oracles and replay

Seed corpora are checked in under `fuzz/corpus/<target>/`. Ordinary tests
replay them in pull-request CI (`tests/fuzz_corpus.rs` in the owning
crate), so a fixed crash stays fixed without a nightly toolchain.

- **Routing.** The planner routes a corpus change to that crate's tests
  only (`relations.toml` `test_input`).
- **Shared oracles.** An oracle shared by a target and a replay test lives
  in `fuzz/oracles/<target>.rs`. Both include it with `#[path]`, so the two
  can't drift. `relations.toml` lists the oracle beside the corpus, so an
  oracle change runs that crate's tests only.
- **Dictionaries and options.** `fuzz/dictionaries/<target>.dict` and
  `<target>.options` ride beside each binary. The options file is libFuzzer
  INI with a `[libfuzzer]` section whose `max_len` matches the target's
  early-return cap.

`scripts/tests/test_ci_contract.py` fails when a target lacks a corpus, a
planner route or a replay test, or when a fuzzed crate is missing from the
pull-request workflow's path filter.

## Workflows

| Workflow           | When                                                                             | What                                                                                                                            |
| ------------------ | -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `cflite-pr.yml`    | Pull requests touching `fuzz/`, the fuzzed crates, or the ClusterFuzzLite config | Builds the targets the change [can reach](#build-time), then 10 minutes, AddressSanitizer, code-change mode through `.clusterfuzzlite/actions/run-fuzzers`; fails on a new crash |
| `cflite-batch.yml` | Daily, and `workflow_dispatch`                                                   | 20 minutes of batch fuzzing in each of three [shards](#build-disk-use), then [crash triage](#fuzz-crash-triage), corpus pruning and a coverage report |

The batch run's triage is private, and its corpus and coverage report are
kept as Actions artifacts.

### Artifact lookups

Both workflows run the same pinned run-fuzzers image, entered through
`scripts/cflite_artifacts.py`, which changes how ClusterFuzzLite finds a
target's corpus or the coverage report:

- **Stock lookup.** ClusterFuzzLite lists every artifact in the repository,
  100 per page, until a name matches. It stops paging only after as many
  artifacts as the first page counted. When none matches (a target added
  since the last batch run) and artifacts expire meanwhile, it keeps
  asking for empty pages. One pull request run asked for 4,840 pages and
  used up the repository's hourly `GITHUB_TOKEN` budget, so other
  workflows failed until the hour reset.
- **Bounded lookup.** Each lookup is one request for the artifacts with
  that name, newest first. The newest one that has not expired and
  downloads from this repository is used; a target without one fuzzes
  from its seeds, as before. Listing every artifact is disabled.

If the image no longer has the methods the script replaces, the job fails
instead of fuzzing with the stock lookup. Bump the image as described in
[Run-fuzzers image](#run-fuzzers-image), then re-test.

> [!IMPORTANT]
> A crash found by the scheduled run, a failed oracle included, is handled
> as a security report: it is filed as a private draft advisory. Fix it
> first, then land its reproducer as `fuzz/corpus/<target>/regression_*` in
> the fixing pull request.

The build config lives in `.clusterfuzzlite/` (`Dockerfile`, `build.sh`,
`project.yaml`). `build.sh` packages every target `cargo fuzz list`
reports, one [shard](#build-disk-use) of them, or the ones a pull request
[can change](#build-time).

### Build time

A pull request's fuzzing took about two hours, and only 17 minutes of one
such run were spent fuzzing. The rest was building all 180 targets and then
checking them. Two things keep it short:

1. **Only targets the change can reach are built.**
   [`scripts/fuzz_affected.py`](../../scripts/fuzz_affected.py) keeps a
   target when the pull request touches its manifest entry, its source, an
   oracle it includes, its corpus or its dictionary; a crate it links, directly or through
   others; a file such a crate embeds; or a dependency whose entry in
   `fuzz/Cargo.lock` changed. The build's own files, the toolchain and
   Cargo's configuration keep every target. A target left out would build to
   the same program as on `main`. Over 103 pull requests the median kept 73
   of 193. `scripts/fuzz_shard.py` then removes the other targets from the
   build's copy of `fuzz/Cargo.toml`, with the dependencies only they use
   (DataFusion serves five). ClusterFuzzLite picks among the kept ones by
   coverage, as before. When none is left, the job ends without a build.
2. **Each built target is started once instead of disassembled.**
   ClusterFuzzLite's "bad build check" runs every target briefly and also
   disassembles it to count sanitizer calls, which took 50 minutes. The
   workflow turns it off, and `check_builds` in
   `scripts/cflite_artifacts.py` starts every target for a few inputs
   before fuzzing. It fails the job when a target doesn't start, fails,
   hangs, or lacks AddressSanitizer, whose runtime must answer
   `ASAN_OPTIONS=help=1`.

A manual run of `cflite-pr.yml` builds every target, and so does the daily
batch run.

### Build memory use

The address sanitizer makes large crates expensive to compile: DataFusion's
physical plan takes over 5 GiB, `bookclerk-library-schema` over 4 GiB and
`bookclerk-library` nearly 4 GiB. A default build starts one job per CPU, and
on four CPUs those crates overlap about halfway through. The build alone then
used 12 GiB of a 16 GiB machine. A GitHub-hosted runner that runs out of memory
is lost without a log and fails 45 minutes later.

So `build.sh` allows one job per 5 GiB of memory, which is three on a
GitHub-hosted runner. The same build then peaked under 10 GiB. It prints the
number it chose at the start of the build.

### Build disk use

Each sanitized binary carries debug info for every crate it links. With 174
targets, the binaries of one build took 107 GB of the 145 GB a GitHub-hosted
runner has, and grew by about 11 GB in four days. These measures keep a build
inside it:

1. Before each build, `.github/actions/cflite-free-disk` removes
   preinstalled SDKs the fuzz jobs never use (.NET, Android, Haskell and the
   CodeQL bundle). The removal runs in the background while the build
   compiles, so it adds no time.
2. Once `cargo fuzz build` finishes, `build.sh` sets the binaries aside,
   deletes the rest of the build tree, and then moves each binary into `$OUT`
   instead of copying it, so a binary is never on disk twice for long.
3. In `cflite-batch.yml`, the `batch`, `triage` and `prune` jobs each build
   and run one of three **shards**. A job sets `CFL_EXTRA_FUZZ_SHARD=i/3`
   (ClusterFuzzLite passes only `CFL_EXTRA_*` variables into the build), and
   `scripts/fuzz_shard.py` narrows the build's own copy of `fuzz/Cargo.toml`
   to every third target by name. Corpora are kept per target, so the shards
   never write to the same one, and a target's corpus survives a change of
   the number of shards. `cflite-pr.yml` isn't split: it builds only the
   targets a pull request [can change](#build-time), in one job.
4. The `coverage` job makes one report out of every target, so it is not
   split. Its binaries need no debug info: `llvm-cov` reads the coverage map
   inside them. The base image's wrapper built them with it, incrementally,
   and then copied the whole build tree, which ran out of disk. `build.sh`
   runs the same `cargo build` without all three, and the build tree then
   takes about 11 GB.
5. The linker compresses the debug info in the address-sanitized binaries
   (`--compress-debug-sections=zlib`), which makes them about 40% smaller.
   Crash reports keep their file and line numbers. It has to be zlib: the
   runner image's symbolizer cannot read zstd.

To add a shard, extend the `shard` lists, the `/3` and the numbered outputs
in `cflite-batch.yml`; `scripts/tests/test_fuzz_crash_triage.py` fails when
the jobs disagree.

`build.sh` prints the free space before and after this, so a job log shows
how close the build came to the limit. `scripts/tests/test_fuzz_crash_triage.py`
fails when a fuzz build in `cflite-pr.yml` or `cflite-batch.yml` does not
free disk first.

The scheduled **workerd pin bump** job
(`.github/workflows/workerd-pin-bump.yml`) also compiles
`bookclerk-workerd` and `bookclerk-plugin-abi-wire`, so it installs `capnproto`
before `cargo build` when a pin bump is eligible.

### Coverage tools

The `coverage` job's report tells `cflite-pr.yml` which targets run the files
a pull request changes, so an empty report makes every pull request fuzz every
target for a few seconds each. The runner image's `llvm-profdata` and
`llvm-cov` can be older than the fuzzers' compiler, and then read none of the
profiles: with a compiler on LLVM 23 and an image on LLVM 22, the job passed
and uploaded an empty report. So:

- The build image installs the toolchain's own `llvm-tools`, and `build.sh`
  packages the two tools with a coverage build.
- `build.sh` measures only the Rust code. The image's clang and the compiler
  also disagree on the format inside a binary: a target that linked C code
  with coverage crashed on exit and lost its whole profile, which left 104 of
  180 targets without coverage.
- `fuzz-crash-triage.py run` puts them first on the path. It fails the job,
  and uploads nothing, when no target has coverage. The job log says how
  many targets have coverage; a target without it is fuzzed on every pull
  request.
- Only the coverage data is uploaded, because every pull request's run
  downloads it. The HTML pages and the targets' own output are dropped.

### Run-fuzzers image

The fuzzers are built in `.clusterfuzzlite/Dockerfile` (on
`gcr.io/oss-fuzz-base/base-builder-rust`) and run in
`gcr.io/oss-fuzz-base/clusterfuzzlite-run-fuzzers`. The two must be built on
the same Ubuntu release: the fuzzers link against the builder's glibc, and a
builder newer than the runner gives binaries that fail to load with
``version `GLIBC_2.xx' not found``.

- Both are pinned by tag and digest, and both track the `v1` tag, which
  upstream rebuilds daily and moves to a new Ubuntu release for both images
  at once.
- The run image is pinned in `.clusterfuzzlite/actions/run-fuzzers/Dockerfile`
  and `.clusterfuzzlite/actions/private-run/Dockerfile`, which the two
  actions build from. The triage step in `cflite-batch.yml` reads the same
  reference from the second one.
- Dependabot's `base-images` group covers `.clusterfuzzlite/` and both
  action directories, so one pull request bumps the builder and the runner
  together. That pull request touches only `.clusterfuzzlite/`, so
  `cflite-pr.yml` fuzzes it with the new pair.
- The two actions live under `.clusterfuzzlite/actions/`, not
  `.github/actions/`: Dependabot refuses a Docker update that changes a file
  under `.github/` ("The request contains invalid or unauthorized changes"),
  which failed every `base-images` run while they were there.
- `scripts/tests/test_fuzz_crash_triage.py` fails when the actions pin
  different references, when the runner tracks a different tag from the
  builder, or when a directory drops out of the Dependabot group.
- The wrapper patches one method of the image's Python package and refuses
  to fuzz when that method is missing, so check a bump's fuzz run before
  merging it.

## Add a target

1. Add a `[[bin]]` to `fuzz/Cargo.toml`.
2. Add a seed folder under `fuzz/corpus/`.
3. Add a `test_input` route in `scripts/ci_plan/relations.toml`.
4. Add a replay test in the owning crate.
5. Put the crate on `cflite-pr.yml`'s path filter.
6. Add a row to the [boundary table](#rust-boundaries).
7. Add an entry to `fuzz/boundaries.toml` (see
   [triage](#fuzz-crash-triage)).

To reproduce locally, run this from `fuzz/` (it needs `capnp` on `PATH`):

```sh
cargo +nightly fuzz run <target>
```

## Fuzz-crash triage

Anyone can read the job logs and artifacts of this public repository. The
stock ClusterFuzzLite `run_fuzzers` action prints each crash's stack and
libFuzzer output (small crashing inputs included) to the log, and uploads
the reproducer as an artifact. So the scheduled workflow never uses it.
Instead:

1. **Fuzz privately.** `batch`, `prune` and `coverage` run the same pinned
   run-fuzzers image through `.clusterfuzzlite/actions/private-run`, which
   runs `scripts/fuzz-crash-triage.py run`. That is the image's own mode,
   with its output in a private log and its crash upload disabled.
   - Corpus and coverage artifacts are unchanged (looked up as in
     [Artifact lookups](#artifact-lookups)), and pull-request fuzzing still
     logs and uploads its crashes. The log shows a crash count.
   - Timeout inputs are kept (`REPORT_TIMEOUTS`), so triage sees them.
   - Every scheduled build sets `bad-build-check: false`, because that
     check runs each target briefly and prints its output to the log.
   - `prune` gives each target `fuzz-seconds` (3600) divided by the
     targets left as a hard deadline for merging its corpus. A target
     whose merge runs past it, or fails, keeps its corpus as it was, and
     the log says so; the other targets are still pruned and the job
     passes. Any other error fails it.
2. **Seal the crashes.** When a `batch` shard kept crashes, it sends them with its
   log to the diagnostics collector as a `fuzz-crashes` sealed report
   (`scripts/sealed_report.py`). That report only hands the crashes to the
   `triage` job: once the run's triage report is stored it leaves the
   Sealed reports page, but it stays readable to its own run (for a
   re-run) and is deleted only after 7 days. When the reproduce step
   failed, or a crash's target binary was missing so it was never tried,
   it stays listed too. See
   [Reading sealed reports](#reading-sealed-reports).
3. **Reproduce and classify.** `triage` reads the crashes back from the
   collector (allowed only within the same run), rebuilds the shard's fuzzers from
   the same commit and runs `fuzz-crash-triage.py reproduce` in the same
   image. Each crash is:
   - re-run, and dropped unless it reproduces;
   - minimized with `-minimize_crash`, except a timeout, out of memory or
     leak, which keeps its original input;
   - classified as a sanitizer error, panic, stack overflow, out of memory,
     timeout, leak, fatal signal, or unknown;
   - marked as a failed oracle when the panic is raised from code under
     `fuzz/`, which changes how its advisory is worded;
   - deduplicated by target, kind and the top three frames of the code
     under test. A crash with no usable frames, such as a wall-clock
     timeout, is keyed by its input instead, so unrelated ones stay apart.

   `triage` ran the fuzzers, so it never holds the App key (see
   [Where the App key may be used](automation.md#where-the-app-key-may-be-used)).
   It hands its output to the `file` job as a second `fuzz-crashes` report.
4. **File.** The `file` job reads each shard's report back and stores it as a
   `fuzz-triage` sealed report, with
   the signatures of the crashes that reproduced
   (`fuzz-crash-triage.py meta`). While any shard's crashes were not all
   tried, it tells the collector to keep the run's crashes reports listed. When nothing reproduced, the collector
   doesn't keep it. Otherwise it keeps it while any draft advisory for
   those signatures is open, then 14 more days, and 90 days at most
   ([ADR](../adr/sealed-report-lifetimes.md)).

   Then `fuzz-crash-triage.py file`, with the
   [automation App](automation.md#automation-app) token, checks the
   findings (`parse_findings`) and files each
   signature not already on record. A signature is on record when a hidden
   `<!-- fuzz-crash-signature: … -->` marker is in any repository
   advisory. See [What gets filed](#what-gets-filed). If GitHub refuses to
   refresh an existing draft, the step still files the rest, then fails
   with a fixed line; re-run the job to retry (the crashes report of the
   run stays readable to it for 7 days).

Every step prints the same fixed line to the public job log whatever it
found. Counts of unique crashes or filed drafts would tell anyone that an
unfixed crash exists. The batch log still shows how many crash files were
kept, and whether the seal and triage steps ran, for each
[shard](#build-disk-use). It names no target.

### What gets filed

- **A draft security advisory** for every crash, before the first release
  too. Drafts are private, and filing them proves the path. A maintainer
  reviews and publishes.
- **A failed oracle** (a panic raised from `fuzz/fuzz_targets/` or
  `fuzz/oracles/`) gets a draft advisory too, titled
  `Fuzz oracle failure in …`. The oracle guards an untrusted-input
  boundary, so a public issue would point at an unfixed weakness. Close
  the draft if the oracle was wrong.
- **Nothing new** for a crash already on record as an advisory.

The draft advisory carries the stack, the reproducer (base64, up to
4 KiB) and a reproduce command.

- **Affected packages** are the target's artifacts from
  `fuzz/boundaries.toml`, with a proposed range `<= <newest tag>` that a
  maintainer confirms, because the crash reproduced on `main`, not on the
  release.
- **Before the first release** no range is proposed. Prereleases count as
  releases; drafts don't.
- **Default severity** is high for memory-safety errors on either side, a
  fatal signal, and anything unrecognized. A denial of service (panic,
  stack overflow, out of memory, timeout) is medium in host code and low
  inside a guest. A leak is low.

> [!NOTE]
> A high-severity advisory asks for the fix in a temporary private fork.
> A maintainer starts that fork, because it needs the Administration
> permission the App doesn't have.

While an advisory on record is still a draft, a run that sees the crash
again rewrites only the automated part of its description: a new
reproducer, boundary or default severity mapping. That is the same way the
[OSV advisories](automation.md#osv-advisories) work. Closed and published
advisories are never touched.

### Reading sealed reports

Crashes and triage output never become artifacts. The jobs send them to
the diagnostics collector, authenticated with the job's GitHub Actions
identity token, and the collector keeps them encrypted
([ADR](../adr/sealed-ci-reports.md)). Only people with the maintain or
admin role on the repository can read them:

1. Sign in to the diagnostics dashboard and open `/sealed` (**Sealed CI
   reports**). A draft advisory links straight to its report.
2. Find the report under its kind and workflow run. **Fuzz crash triage**
   holds `findings.json`, the minimized inputs under `inputs/` and the
   logs, and lists the advisories it backs; **Fuzz crashes** holds the raw
   inputs under `artifacts/` and the batch log, until the triage report
   replaces it. A second **Fuzz crashes** report that stays listed is
   triage output whose filing failed.
3. Download it and unpack it with `tar -xzf <file>` in a new folder.

Each download is written to the dashboard's access log under your name.
The page says when each report is deleted, with the year.

### Boundaries file

`fuzz/boundaries.toml` maps every target to its crate, who controls its
input, whether it runs host-side, and which shipped artifacts contain it.
`scripts/tests/test_fuzz_crash_triage.py` fails when a target in
`fuzz/Cargo.toml` or in the [boundary table](#rust-boundaries) lacks an
entry. So adding a target means adding one there too.

- A new sanitizer needs a matrix entry in both jobs, and outputs of its own
  (each `crashes-<shard>` output holds one report ID).
- A new run-fuzzers image digest is bumped as described in
  [Run-fuzzers image](#run-fuzzers-image), and re-tested.

## Next steps

- [ADR: Untrusted-input fuzzing](../adr/untrusted-input-fuzzing.md): why
  every boundary is fuzzed.
- [Continuous integration](ci.md): how replay tests are planned.
- [Repository automation](automation.md): the App and the advisory
  workflows triage shares.
